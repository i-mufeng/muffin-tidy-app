//! Real native fitting through the same worker and progress registration as
//! the desktop. The only labels in this synthetic exercise are deterministic
//! choices; no accuracy or activation claim can follow from this development set.
use super::*;
use crate::vision::{
    cache::{Hit, Key},
    pixels::POLICY,
};
use tidy_catalog::{
    analysis::trials::{TrialChoice, TrialPlan},
    decisions::Query,
};

fn seed(c: &mut Catalog, source: &Path) -> Result<()> {
    // With no EXIF timestamps, each independent import batch is one event.
    for event in 0..=100 {
        let input = source.join(format!("burst-{event}"));
        fs::create_dir(&input)?;
        for member in 0..if event == 100 { 5 } else { 4 } {
            let image = image::RgbImage::from_fn(160, 128, |x, y| {
                let pattern = if (x / 5 + y / 5 + member) % 2 == 0 {
                    35
                } else {
                    145
                };
                image::Rgb([pattern + event, y as u8 + 48, 30 + member as u8 * 40])
            });
            image.save(input.join(format!("{event}-{member}.png")))?;
        }
        let batch = c
            .inventory_source(&id(), &input, &Default::default())?
            .batch_id;
        c.start_import(&id(), &batch, &input)?;
        c.assemble(&batch)?;
    }
    let by_name = c
        .matching(&Query::default())?
        .into_iter()
        .map(|a| {
            (
                a.members[0].name.clone(),
                Revision {
                    asset_id: a.asset_id,
                    asset_rev: a.asset_rev,
                    decision_rev: a.decision_rev,
                },
            )
        })
        .collect::<HashMap<_, _>>();
    assert_eq!(by_name.len(), 405);
    let asset = |g: usize, i: usize| by_name[&format!("{g}-{i}.png")].clone();
    for block in 0..=5 {
        let dev = block == 5;
        let mut groups = vec![];
        if dev {
            groups.push((0..5).map(|i| asset(100, i)).collect::<Vec<_>>());
        } else {
            for g in block * 20..block * 20 + 20 {
                for (a, b) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3)] {
                    groups.push(vec![asset(g, a), asset(g, b)]);
                }
            }
        }
        let mut trial = c.trial_open(
            &id(),
            &TrialPlan {
                seq: c.change_seq()?,
                split: if dev { "dev" } else { "train" }.into(),
                groups: groups.clone(),
                events: vec![],
            },
        )?;
        for (i, members) in groups.iter().enumerate() {
            trial = c.trial_choice(
                &id(),
                &TrialChoice {
                    seq: trial.seq,
                    trial_id: trial.trial_id.clone(),
                    group_id: trial.groups[i].group_id.clone(),
                    action: "choose".into(),
                    first: Some(members[0].asset_id.clone()),
                    ..Default::default()
                },
            )?;
        }
        assert_eq!(trial.state, "sealed");
    }
    Ok(())
}

#[test]
#[ignore = "requires P9_PACK, P9_BACKEND and exclusive use of the app registry"]
fn real_personal_fit() -> Result<()> {
    let pack = dunce::canonicalize(std::env::var_os("P9_PACK").context("set P9_PACK")?)?;
    let backend = std::env::var("P9_BACKEND")?;
    ensure!(matches!(backend.as_str(), "cpu" | "cuda"), "set P9_BACKEND");
    let temp = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir())?)?;
    let [index, media, source, cache] =
        ["index", "media", "source", "cache"].map(|name| temp.path().join(name));
    for dir in [&index, &media, &source, &cache] {
        fs::create_dir(dir)?;
    }
    let mut reg = Registry::default();
    let root = reg.grant(&index)?;
    let originals = reg.grant(&media)?;
    let package = reg.grant(&pack)?;
    let session = reg.handle(
        &json!({"action":"open","create":true,"root":root["token"],"media":originals["token"]}),
        |_| {},
    )?["session"]
        .clone();
    let c = &mut reg.current.as_mut().unwrap().catalog;
    seed(c, &source)?;
    let before = c.matching(&Query::default())?;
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
        local_vision::handle(&req, action, Progress::pending_publish(&req)?, |_| {})
            .with_context(|| action.to_owned())
    };
    let initial = call("preference_status", json!({}))?;
    assert_eq!(initial["training"]["missing_pairs"], 500);
    let tech = call(
        "preference_fit",
        json!({"seq":initial["seq"],"branch":"technical"}),
    )?;
    assert_eq!(tech["candidate"]["stats"]["pairs"], 500);
    assert_eq!(tech["candidate"]["branch"], "technical");
    let config = call(
        "vision_configure",
        json!({"package":package["token"],"cuda":backend=="cuda"}),
    )?;
    assert_eq!(config["cuda"], backend == "cuda");
    let result = call(
        "preference_fit",
        json!({"seq":tech["seq"],"branch":"semantic","revision":config["revision"]}),
    )?;
    let run = &result["candidate"];
    assert_ne!(run["model_key"], tech["candidate"]["model_key"]);
    assert_eq!(run["branch"], "semantic");
    assert_eq!(run["stats"]["pairs"], 500);
    assert_eq!(run["stats"]["events"], 100);
    assert_eq!(run["dev"]["vs_technical"]["events"], 1);
    assert_eq!(run["eligible"], false);
    assert!(run["test"].is_null());
    let gate = json!({"seq":result["seq"],"model_key":run["model_key"],"report_digest":run["report_digest"],"revision":config["revision"],"real_events":true});
    assert!(call("preference_activate", gate.clone()).is_err());
    assert!(call("preference_test", gate).is_err());
    assert_eq!(result["source"], "fixed");
    let guard = state()?;
    let c = &guard.current.as_ref().unwrap().catalog;
    assert_eq!(before, c.matching(&Query::default())?);
    // A silent fallback to a CPU worker cannot count as a CUDA pass.
    let generation = c.vision_clear_generation()?;
    let mut db = Cache::open(&cache, c.library_id(), c.epoch(), generation)?;
    for a in &before {
        let m = &a.members[0];
        let sha = c.file_digest(&m.file_id)?;
        let key = Key::new(
            &sha,
            &m.role,
            None,
            POLICY,
            config["model"].as_str().unwrap(),
            config["package"].as_str().unwrap(),
            &backend,
        )?;
        let Hit::Vector(v) = db.read(std::slice::from_ref(&key), false)?.remove(0) else {
            bail!("missing {backend} vector")
        };
        assert!(c.vision_cache_accepted(
            &m.file_id,
            &sha,
            key.digest(),
            &key.payload_digest(Some(&v)),
            generation
        )?);
    }
    println!(
        "P12 {backend}: {} verified descriptors, 500 pairs, 100 events",
        before.len()
    );
    Ok(())
}
