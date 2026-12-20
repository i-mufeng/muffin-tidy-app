//! Native opt-in run using only generated media and an in-memory transport.
use super::*;
use crate::vision::frames;
use std::fs;
use tidy_catalog::decisions::Query;

fn embed(jpeg: &[u8], clip: &[u8], modern: bool) -> Vec<u8> {
    let len = clip.len();
    let xml = if modern {
        format!(
            r#"<x xmlns:cam="http://ns.google.com/photos/1.0/camera/" xmlns:im="http://ns.google.com/photos/1.0/container/item/" cam:MotionPhoto="1">
        <Container:Directory><rdf:Seq>
        <rdf:li><Container:Item im:Semantic="Primary" im:Mime="image/jpeg"/></rdf:li>
        <rdf:li><Container:Item im:Semantic="MotionPhoto" im:Mime="video/mp4" im:Length="{len}"/></rdf:li>
        </rdf:Seq></Container:Directory></x>"#
        )
    } else {
        format!("<x GCamera:MicroVideo='1' GCamera:MicroVideoOffset='{len}'/>")
    };
    let xmp = format!("http://ns.adobe.com/xap/1.0/\0{xml}");
    let mut bytes = b"\xff\xd8\xff\xe1".to_vec();
    bytes.extend_from_slice(&((xmp.len() + 2) as u16).to_be_bytes());
    bytes.extend_from_slice(xmp.as_bytes());
    bytes.extend_from_slice(&jpeg[2..]);
    bytes.extend_from_slice(clip);
    bytes
}

#[test]
#[ignore = "requires Windows Media Foundation, HEIF, HEVC and ffmpeg, exclusive app cache"]
fn generated_five_formats() -> Result<()> {
    let _guard = REGISTRY_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir()?;
    let [root, media, source, cache] =
        ["catalog", "media", "source", "cache"].map(|d| tmp.path().join(d));
    for dir in [&root, &media, &source, &cache] {
        fs::create_dir(dir)?;
    }
    let same = derivative::synthetic(0)?;
    fs::write(source.join("alpha.jpg"), &same.jpeg)?;
    fs::write(source.join("beta.jpg"), &same.jpeg)?;
    frames::fixture(&source.join("alpha.mov"), "null")?;
    frames::fixture(&source.join("beta.mp4"), "hflip")?;
    fs::write(
        source.join("apple.heic"),
        include_bytes!("../../../vision/heic/quadrants.heic"),
    )?;
    frames::fixture(&source.join("apple.mov"), "vflip")?;
    for (i, modern) in [false, true].into_iter().enumerate() {
        let clip = frames::fixture(
            &tmp.path().join(format!("part{i}.mp4")),
            ["negate", "hflip,vflip"][i],
        )?;
        let cover = derivative::synthetic(i + 1)?;
        let jpeg = embed(&cover.jpeg, &clip, modern);
        fs::write(source.join(format!("embedded{i}.jpg")), jpeg)?;
    }
    let mut reg = Registry::default();
    let index = reg.grant(&root)?;
    let originals = reg.grant(&media)?;
    let token = reg.start(
        "open",
        &json!({"create":true,"root":index["token"],"media":originals["token"]}),
    )?["session"]
        .clone();
    let cat = &mut reg.current.as_mut().unwrap().catalog;
    let input = dunce::canonicalize(source)?;
    let batch = cat
        .inventory_source(&id(), &input, &Default::default())?
        .batch_id;
    cat.start_import(&id(), &batch, &input)?;
    cat.assemble(&batch)?;
    let mut all = Vec::new();
    let mut clip_path = None;
    for mut a in cat.matching(&Query::default())? {
        let rev = |v: &tidy_catalog::decisions::Asset| Revision {
            asset_id: v.asset_id.clone(),
            asset_rev: v.asset_rev,
            decision_rev: v.decision_rev,
        };
        if a.state == "needs_review" {
            a = cat.revise_assets(&id(), &[rev(&a)])?;
        }
        let m = a
            .members
            .iter()
            .find(|m| matches!(m.role.as_str(), "still" | "embedded"))
            .context("not a motion photo")?;
        if m.name == "alpha.jpg" {
            let file = a.members.iter().find(|x| x.role == "motion").unwrap();
            clip_path = Some(cat.file_path(&file.file_id)?);
        }
        all.push((m.name.clone(), rev(&a)));
    }
    all.sort_by_key(|a| a.0.clone());
    assert_eq!(
        all.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        [
            "alpha.jpg",
            "apple.heic",
            "beta.jpg",
            "embedded0.jpg",
            "embedded1.jpg"
        ]
    );
    let members = all.into_iter().map(|(_, r)| r).collect::<Vec<_>>();
    let seq = cat.change_seq()?;
    local_vision::set_cache(cache.clone());
    *state()? = reg;
    let _cleanup = Cleanup;
    *transport::FAKE.lock().unwrap() = Some(fake);
    CALLS.store(0, Ordering::SeqCst);
    // Each playback token must identify the video, not the outer JPEG.
    for r in &members {
        crate::catalog::motion::check_test_range(
            &STATE,
            &json!({"session":token,"asset_id":r.asset_id,"asset_rev":r.asset_rev}),
        )?;
    }
    state()?.current.as_mut().unwrap().playback.clear();
    let local = |action: &str, mut req: Value| {
        req["session"] = token.clone();
        req["action"] = json!(action);
        req["operation_id"] = json!(id());
        analysis::handle(&req, action, |_| {})
    };
    let trial = local(
        "trial_open",
        json!({"motion":true,"plan":{"seq":seq,"groups":[members],"split":"dev"}}),
    )?;
    let group = &trial["groups"][0];
    let choose = json!({"choice":{"seq":trial["seq"],"trial_id":trial["trial_id"],"group_id":group["group_id"],"first":members[0].asset_id,"action":"choose"}});
    for (n, r) in members.iter().enumerate() {
        let mut req = json!({"motion":true,"member":r,"trial_id":trial["trial_id"],"group_id":group["group_id"],"asset_id":r.asset_id,"asset_rev":r.asset_rev,"x":0.5,"y":0.5,"zoom":1});
        if n == 4 {
            req["motion"] = json!(false);
            local("analysis_crop", req.clone())?;
            assert!(local("trial_choice", choose.clone()).is_err());
            req["motion"] = json!(true);
        }
        let pics = local("analysis_crop", req)?;
        assert_eq!(pics.as_array().unwrap().len(), 3);
    }
    assert_eq!(local("trial_choice", choose)?["state"], "sealed");
    let seq = with_session(&json!({"session":token}), |s| {
        let c = &mut s.catalog;
        c.review_configure(
            &id(),
            Some("mock-only"),
            true,
            &Limits {
                batch_micros: 1_000_000,
                day_micros: 5_000_000,
                day_requests: 100,
            },
            now(),
        )?;
        let trial = Trial {
            pair: true,
            four: true,
            reverse: true,
            valid: 3,
            verified: true,
            billed_micro: Some(840),
            ..Default::default()
        };
        Store::open(c)?.save_pilot(c, &trial)?;
        c.change_seq()
    })?;
    let call = |action: &str, mut req: Value| {
        req["action"] = json!(action);
        req["session"] = token.clone();
        req["operation_id"] = json!(id());
        handle(&req, action, queued(&req))
    };
    let plan = |ids: &[usize], slots: &[u8]| {
        let selected = ids.iter().map(|&i| members[i].clone()).collect::<Vec<_>>();
        let mut views = vec![];
        for r in &selected {
            for &slot in slots {
                views.push(json!({"asset_id":r.asset_id,"slot":slot}));
            }
        }
        call(
            "review_preview",
            json!({"seq":seq,"query":{"filter":"all"},"profile":"cpu","groups":[{"selected":selected,"mode":"send","refresh":false,"frames":views}]}),
        )
    };
    let confirm = |p: &Value| {
        call(
            "review_confirm",
            json!({"plan_id":p["plan_id"],"digest":p["digest"]}),
        )
    };
    let advance = |p: &Value| {
        call(
            "review_advance",
            json!({"plan_id":p["plan_id"],"request_id":p["groups"][0]["request_id"],"version":1}),
        )
    };
    assert!(plan(&[0, 2], &[]).is_err());
    assert!(plan(&[0, 2], &[1, 1]).is_err());
    let full = plan(&[0, 1, 2, 3], &[1, 2])?;
    assert_eq!(full["reserve_micro"], 41_780);
    assert_eq!(full["groups"][0]["frame_micro"], 19_661);
    let mut urls = vec![];
    for row in full["groups"][0]["pictures"].as_array().unwrap() {
        assert_eq!(row["frames"][0]["pts_100ns"], 5_000_000);
        assert_eq!(row["frames"][1]["pts_100ns"], 15_000_000);
        for view in std::iter::once(row).chain(row["frames"].as_array().unwrap()) {
            let req = HttpRequest::builder()
                .uri(view["url"].as_str().unwrap())
                .body(vec![])?;
            let jpeg = image(&*state()?, &req).unwrap();
            assert_eq!(jpeg.len(), view["bytes"].as_u64().unwrap() as usize);
            assert!(jpeg.ends_with(&[255, 217]));
            urls.push(req);
        }
    }
    assert_eq!(urls.len(), 12);
    confirm(&full)?;
    let after = advance(&full)?;
    assert_eq!(after["used_calls"], 1);
    assert_eq!(after["jobs"][0]["scope"], "with_frames");
    assert!(after["jobs"][0]["result"].is_object());
    for req in urls {
        assert!(image(&*state()?, &req).is_none());
    }
    assert_eq!(plan(&[0, 1, 2, 3], &[1, 2])?["calls"], 0);
    let second = plan(&[0, 4], &[2])?;
    assert_eq!(second["groups"][0]["pictures"][0]["frames"][0]["slot"], 2);
    confirm(&second)?;
    let cover = plan(&[0, 4], &[])?;
    assert!(advance(&second).is_err());
    assert_eq!(cover["groups"][0]["scope"], "cover_only");
    assert_eq!(cover["calls"], 1);
    confirm(&cover)?;
    advance(&cover)?;
    let enriched = plan(&[0, 4], &[1, 2])?;
    assert_eq!(enriched["calls"], 1);
    let labels = |plan: &Value| {
        plan["groups"][0]["pictures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["asset_id"].clone(), p["selection_no"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(&cover), labels(&enriched));
    assert_eq!(labels(&second), labels(&enriched));
    assert_eq!(enriched["reserve_micro"], 27_034);
    confirm(&enriched)?;
    advance(&enriched)?;
    assert_eq!(plan(&[0, 4], &[1, 2])?["calls"], 0);
    assert_eq!(plan(&[0, 4], &[])?["calls"], 0);
    let changed = plan(&[0, 4], &[2])?;
    assert_eq!(changed["calls"], 1);
    confirm(&changed)?;
    let path = clip_path.unwrap();
    assert!(dunce::canonicalize(&path)?.starts_with(dunce::canonicalize(&media)?));
    let original = fs::read(&path)?;
    let stamp = filetime::FileTime::from_last_modification_time(&fs::metadata(&path)?);
    let mut swap = original.clone();
    swap[24] ^= 1;
    fs::write(&path, swap)?;
    filetime::set_file_mtime(&path, stamp)?;
    assert!(advance(&changed).is_err());
    fs::write(&path, original)?;
    assert!(advance(&changed).is_err());
    assert_eq!(CALLS.load(Ordering::SeqCst), 3);
    Ok(())
}
