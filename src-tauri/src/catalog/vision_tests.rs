//! Uses process-global registry/cache paths. Run just this test with
//! P9_PACK set to the verified CPU pack and --ignored --exact.
use super::*;
use crate::vision::cache::Cache;
use filetime::{set_file_mtime, FileTime};
use std::fs;

mod personal;

fn seal_dev(
    call: &impl Fn(&str, Value) -> Result<Value>,
    before: &Value,
    members: &[Value],
) -> Result<Value> {
    let trial = call(
        "trial_open",
        json!({"plan":{"seq":before["seq"],"split":"dev","groups":[members]}}),
    )?;
    let group_id = &trial["groups"][0]["group_id"];
    for member in members {
        let preview = call(
            "analysis_crop",
            json!({"trial_id":trial["trial_id"],"group_id":group_id,
            "asset_id":member["asset_id"],"asset_rev":member["asset_rev"],"x":0.5,"y":0.5,"zoom":1}),
        )?;
        assert!(preview
            .as_str()
            .is_some_and(|p| p.starts_with("data:image/jpeg")));
    }
    let first = &members[1]["asset_id"];
    let sealed = call(
        "trial_choice",
        json!({"choice":{"trial_id":trial["trial_id"],"group_id":group_id,
        "action":"choose","first":first,"acceptable":[],"required":[first],"elapsed_ms":360,"seq":trial["seq"]}}),
    )?;
    assert_eq!(sealed["state"], "sealed");
    Ok(trial["trial_id"].clone())
}

#[test]
#[ignore = "requires P9_PACK and exclusive use of the app registry"]
fn real_cpu_shortlist() -> Result<()> {
    let pack = dunce::canonicalize(std::env::var_os("P9_PACK").context("set P9_PACK")?)?;
    let temp = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir())?)?;
    let [index, media, source, cache] =
        ["index", "media", "source", "cache"].map(|name| temp.path().join(name));
    for dir in [&index, &media, &source, &cache] {
        fs::create_dir(dir)?;
    }
    // Eight distinct frames leave at least one outside both shortlists,
    // even if their only shared candidate is the technical winner.
    const COUNT: usize = 8;
    for i in 0..COUNT {
        let frame = image::RgbImage::from_fn(256, 224, |x, y| {
            let blue = if x < 32 && y < 32 { i as u8 * 30 } else { 120 };
            image::Rgb([x as u8, y as u8, blue])
        });
        let path = source.join(format!("burst-{i}.jpg"));
        frame.save(&path)?;
        set_file_mtime(path, FileTime::from_unix_time(1_735_689_600, 0))?;
    }
    let mut reg = Registry::default();
    let root = reg.grant(&index)?;
    let originals = reg.grant(&media)?;
    let src = reg.grant(&source)?;
    let package = reg.grant(&pack)?;
    let opened = reg.handle(
        &json!({"action":"open","create":true,"root":root["token"],"media":originals["token"]}),
        |_| {},
    )?;
    let session = &opened["session"];
    let batch = reg.handle(
        &json!({"action":"inventory","operation_id":id(),"session":session,
        "source":src["token"],"include_hidden":false,"include_unknown":false}),
        |_| {},
    )?;
    reg.handle(
        &json!({"action":"import","operation_id":id(),"session":session,
        "source":src["token"],"batch_id":batch["batch_id"]}),
        |_| {},
    )?;
    local_vision::set_cache(cache.clone());
    *state()? = reg;
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Ok(mut reg) = state() {
                *reg = Registry::default();
            }
        }
    }
    let _cleanup = Cleanup;
    let call = |action: &str, mut req: Value| {
        req["action"] = json!(action);
        req["operation_id"] = json!(id());
        req["session"] = session.clone();
        match action {
            "page" => state()?.handle(&req, |_| {}),
            "vision_configure" | "vision_disconnect" | "vision_analyze" | "trial_comparison" => {
                local_vision::handle(&req, action, Progress::pending_publish(&req)?, |_| {})
            }
            _ => analysis::handle(&req, action, |_| {}),
        }
        .with_context(|| action.to_owned())
    };
    let query = json!({"filter":"all","limit":12});
    let before = call("page", json!({"query":query}))?;
    let members = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            json!({
                "asset_id":a["asset_id"],"asset_rev":a["asset_rev"],"decision_rev":a["decision_rev"]
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(members.len(), COUNT);
    let trial = seal_dev(&call, &before, &members)?;
    let baseline = call("trial_report", json!({"trial_id":trial}))?;
    assert_eq!(baseline["compressed_hit_at_four"]["total"], 1);
    let config = call(
        "vision_configure",
        json!({"package":package["token"],"cuda":false}),
    )?;
    assert_eq!(config["installed"], true);
    let profile = json!({"profile":"cpu","query":query});
    let request = |page: &Value| {
        json!({"seq":page["seq"],"revision":config["revision"],"query":query,
        "profile":"cpu","snapshots":[page["groups"][0]["snapshot_id"]],"preferred":{}})
    };
    let rules = call("suggestions", profile.clone())?;
    assert_eq!(rules["total"], 1);
    assert_eq!(rules["analyzed"], COUNT);
    let group = &rules["groups"][0];
    let req = request(&rules);
    let cold = call("vision_analyze", req.clone())?;
    assert_eq!(
        cold["groups"][0]["backend"], "cpu",
        "{}",
        cold["groups"][0]["note"]
    );
    assert_eq!(cold["computed"], COUNT);
    assert_eq!(cold["hits"], 0);
    let picks = cold["groups"][0]["group"]["candidates"].as_array().unwrap();
    assert_eq!(picks.len(), 4);
    assert_eq!(picks[0], group["candidates"][0]);
    let warm = call("vision_analyze", req.clone())?;
    assert_eq!(warm["groups"], cold["groups"]);
    assert_eq!(warm["hits"], COUNT);
    assert_eq!(warm["computed"], 0);

    // A manual replacement is honored by the semantic pass but remains advisory.
    let replacement = members
        .iter()
        .find(|r| {
            !picks.contains(&r["asset_id"])
                && !group["candidates"]
                    .as_array()
                    .unwrap()
                    .contains(&r["asset_id"])
        })
        .unwrap();
    let snapshot = group["snapshot_id"].as_str().unwrap();
    let swap =
        json!({"query":query,"profile":"cpu","snapshot_id":snapshot,"selected":[replacement]});
    let swapped = call("vision_swap", swap.clone())?;
    assert_eq!(swapped["candidates"][0], replacement["asset_id"]);
    let mut pinned = req.clone();
    pinned["preferred"][snapshot] = json!([replacement]);
    let manual = call("vision_analyze", pinned)?;
    assert_eq!(manual["groups"][0]["backend"], "cpu");
    assert_eq!(
        manual["groups"][0]["group"]["candidates"][0],
        replacement["asset_id"]
    );
    assert_eq!(manual["hits"], COUNT);
    assert_eq!(
        call("suggestions", profile.clone())?["groups"],
        rules["groups"]
    );

    // Same size and mtime preserve the original page token. Even a warm hit
    // must verify the entire managed file before accepting any group vector.
    let asset = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["asset_id"] == replacement["asset_id"])
        .unwrap();
    let file = asset["members"][0]["file_id"].as_str().unwrap();
    let (path, (root, library, epoch, generation)) = {
        let reg = state()?;
        let cat = &reg.current.as_ref().unwrap().catalog;
        (cat.file_path(file)?, local_vision::clear(cat)?)
    };
    assert!(dunce::canonicalize(&path)?.starts_with(&media));
    let original = fs::read(&path)?;
    let time = FileTime::from_last_modification_time(&fs::metadata(&path)?);
    let mut changed = original.clone();
    changed[20] ^= 1;
    fs::write(&path, changed)?;
    set_file_mtime(&path, time)?;
    assert_eq!(fs::metadata(&path)?.len(), original.len() as u64);
    assert_eq!(
        FileTime::from_last_modification_time(&fs::metadata(&path)?),
        time
    );
    assert!(call("vision_swap", swap).is_err());
    let invalid = call("vision_analyze", req.clone())?;
    assert_eq!(invalid["groups"][0]["backend"], "rules");
    assert_eq!(invalid["groups"][0]["group"], *group);
    assert_eq!(invalid["hits"], 0);
    assert_eq!(invalid["computed"], 0);
    fs::write(&path, original)?;
    set_file_mtime(&path, time)?;
    assert_eq!(call("vision_analyze", req)?["hits"], COUNT);

    let comparison = json!({"trial_id":trial,"seq":rules["seq"],"revision":config["revision"]});
    // Cancel through the command registry on the first progress event.
    // The development set must still be available for a fresh comparison.
    let operation = id();
    let mut cancel = comparison.clone();
    cancel["operation_id"] = json!(operation);
    cancel["session"] = session.clone();
    cancel["action"] = json!("trial_comparison");
    let canceled = std::cell::Cell::new(false);
    let result = local_vision::handle(
        &cancel,
        "trial_comparison",
        Progress::pending_publish(&cancel)?,
        |_| {
            catalog_cancel(session.as_str().unwrap().into(), operation.clone(), None).unwrap();
            canceled.set(true);
        },
    );
    assert!(canceled.get() && result.is_err());
    assert!(state()?
        .current
        .as_ref()
        .unwrap()
        .catalog
        .saved_comparison(trial.as_str().unwrap())?
        .is_none());
    // Simulate a restore with a frozen P8 report and no derived frames.
    call(
        "analysis_edit",
        json!({"edit":{"action":"clear","seq":rules["seq"],"revisions":[],"choice":null,"elapsed_ms":null}}),
    )?;
    let after_clear = call("page", json!({"query":query}))?;
    let comparison =
        json!({"trial_id":trial,"seq":after_clear["seq"],"revision":config["revision"]});
    let report = call("trial_comparison", comparison.clone())?;
    assert_eq!(report["semantic_groups"], 1);
    assert_eq!(report["fallback_groups"], 0);
    assert_eq!(report["baseline"], baseline);
    for arm in ["current", "quality_pool", "explore_last"] {
        assert_eq!(report[arm]["compressed_hit_at_four"]["total"], 1);
    }
    let generation = generation + 1;
    let mut stale = Cache::open(&root, &library, &epoch, generation)?;
    let before_clear = call("suggestions", profile.clone())?;
    let seq = &before_clear["seq"];
    call(
        "analysis_edit",
        json!({"edit":{"action":"clear","seq":seq,"revisions":[],"choice":null,"elapsed_ms":null}}),
    )?;
    assert!(stale.read(&[], false).is_err());
    assert!(Cache::open(&root, &library, &epoch, generation).is_err());
    assert_eq!(
        state()?
            .current
            .as_ref()
            .unwrap()
            .catalog
            .vision_clear_generation()?,
        generation + 1
    );
    assert!(call("vision_analyze", request(&before_clear)).is_err());
    let fresh = call("analyze", profile)?;
    let rebuilt = call("vision_analyze", request(&fresh))?;
    assert_eq!(rebuilt["hits"], 0);
    assert_eq!(rebuilt["computed"], COUNT);
    assert_eq!(rebuilt["groups"][0]["backend"], "cpu");
    if config["cuda_available"] == true {
        // Simulate a device allocation failure after a successful four-image
        // batch. Neither the batch-one retry nor CPU may splice in its results.
        let enabled = call(
            "vision_configure",
            json!({"package":package["token"],"cuda":true}),
        )?;
        let mut request = request(&fresh);
        request["revision"] = enabled["revision"].clone();
        crate::vision::CUDA_OOM_AFTER.set(Some(4));
        let fallback = call("vision_analyze", request.clone())?;
        crate::vision::CUDA_OOM_AFTER.set(None);
        assert_eq!(fallback["computed"], 4);
        assert_eq!(fallback["retries"], 2);
        assert_eq!(fallback["groups"], rebuilt["groups"]);
        let retry = call("vision_analyze", request)?;
        assert_eq!(retry["computed"], COUNT - 4);
        assert_eq!(retry["hits"], 4);
        assert_eq!(retry["groups"][0]["backend"], "cuda");
    }
    call("vision_disconnect", json!({}))?;
    assert_eq!(call("trial_comparison", comparison)?, report);
    assert_eq!(
        call("page", json!({"query":query}))?["items"],
        before["items"]
    );
    Ok(())
}
