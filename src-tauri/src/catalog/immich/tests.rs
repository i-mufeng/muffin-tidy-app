use super::*;
use tidy_catalog::{
    decisions::{Change, Query},
    Catalog,
};

#[test]
fn bases_are_canonical_and_ambiguous_privacy_is_closed() {
    assert_eq!(
        normalize("https://EXAMPLE.invalid:8443/gallery/").unwrap(),
        "https://example.invalid:8443/gallery/api"
    );
    for bad in [
        "http://example.invalid",
        "https://user:x@example.invalid",
        "https://example.invalid/#frag",
        "https://example.invalid/../api",
        "https://example.invalid/a%2fb",
        "https://example.invalid?key=x",
    ] {
        assert!(normalize(bad).is_err());
    }
    let mut row = json!({"id":id(),"albumName":"Trip","albumUsers":[{"role":"owner","user":{"id":"one"}}],"shared":false});
    assert!(!parse_album(&row, "one").unwrap().private);
    row["hasSharedLink"] = json!(false);
    assert!(parse_album(&row, "one").unwrap().private);
    assert!(!parse_album(&row, "two").unwrap().private);
    row["albumUsers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"viewer","user":{"id":"two"}}));
    assert!(!parse_album(&row, "one").unwrap().private);
}

#[test]
fn probe_retries_transient_failures_but_missing_capabilities_remain_read_only() {
    for failure in [Failure::Unsent, Failure::Unknown, Failure::RetryAfter(27)] {
        assert_eq!(optional_probe(Err(failure)), Err(failure));
    }
    for failure in [Failure::Denied, Failure::Unsupported] {
        assert_eq!(optional_probe(Err(failure)), Ok(Value::Null));
    }
    assert_eq!(optional_probe(Ok(json!([]))), Ok(json!([])));
}

#[test]
fn frozen_plan_rechecks_only_its_album_without_relaxing_privacy() {
    let account = id();
    let rows = (0..12)
        .map(|n| json!({"id":id(),"albumName":format!("Album {n}"),"albumUsers":[{"role":"owner","user":{"id":account}}],"shared":false,"hasSharedLink":false}))
        .collect::<Vec<_>>();
    let list = json!(rows);
    let mut reads = 0;
    let mut load = |key: &str| {
        reads += 1;
        Ok(rows.iter().find(|r| r["id"] == key).unwrap().clone())
    };
    let all = inspect_albums(&list, &account, None, &mut load).unwrap();
    assert_eq!(all.len(), 12);
    let target = Some(all[6].id.as_str());
    let one = inspect_albums(&list, &account, target, &mut load).unwrap();
    assert_eq!(one, all[6..7]);
    assert_eq!(reads, 13);
    let absent = inspect_albums(&list, &account, Some(&id()), |_| unreachable!()).unwrap();
    assert!(absent.is_empty());
    let shared = inspect_albums(&list, &account, target, |_| {
        let mut updated = rows[6].clone();
        updated["hasSharedLink"] = json!(true);
        Ok(updated)
    })
    .unwrap();
    assert!(!shared[0].private);
    let mut ambiguous = list.clone();
    ambiguous[11]["id"] = json!(all[6].id.to_uppercase());
    assert_eq!(
        inspect_albums(&ambiguous, &account, target, |_| Ok(rows[6].clone())),
        Err(Failure::Unsupported)
    );
    assert_eq!(
        inspect_albums(&list, &account, target, |_| Err(Failure::RetryAfter(45))),
        Err(Failure::RetryAfter(45))
    );
}

#[test]
fn individual_and_album_links_require_well_formed_owner_evidence() {
    let (user, asset, album) = (id(), id(), id());
    let check = |links| links_private(&links, &user, &asset, std::slice::from_ref(&album));
    for (kind, key, val) in [
        ("INDIVIDUAL", "assets", json!([{"id":asset.to_uppercase()}])),
        ("ALBUM", "album", json!({"id":album.to_uppercase()})),
    ] {
        let mut link = json!({"type":kind,"userId":user});
        link[key] = val;
        assert!(!check(json!([link])).unwrap());
        link["userId"] = json!(id());
        assert!(check(json!([link])).is_err());
    }
    assert!(
        check(json!([{"userId":user,"type":"INDIVIDUAL","assets":[{"id":"invalid"}]}])).is_err()
    );
    assert!(check(json!([])).unwrap());
}

#[test]
fn unknown_contract_cannot_send_even_a_checksum() {
    let mut c = Immich::new(
        Endpoint {
            api_base: "https://example.invalid/api".into(),
            credential_rev: id(),
            destination_id: id(),
        },
        "test",
    )
    .unwrap();
    assert!(matches!(
        c.check(&[Check {
            file_id: id(),
            sha1: "1234".into()
        }]),
        Err(Failure::Unsupported)
    ));
    assert!(matches!(
        c.add_to_album(&id(), &id()),
        Err(Failure::Unsupported)
    ));
}

// The only non-TLS transport lives inside the test binary. The harness must
// create a disposable loopback server and a fresh empty, private QA album.
#[test]
#[ignore = "requires a throwaway Immich instance and synthetic video"]
fn isolated_publication() -> Result<()> {
    exercise_immich(false, false)
}

#[test]
#[ignore = "requires a disposable Immich server and synthetic pairs"]
fn isolated_motion_publication() -> Result<()> {
    exercise_immich(true, false)?;
    exercise_immich(true, true)
}

fn exercise_immich(motion: bool, collision: bool) -> Result<()> {
    let port: u16 = std::env::var("MUFFIN_TEST_IMMICH_PORT")?.parse()?;
    let mut client = Immich::new(
        Endpoint {
            api_base: format!("https://127.0.0.1:{port}/api"),
            credential_rev: id(),
            destination_id: id(),
        },
        &std::env::var("MUFFIN_TEST_IMMICH_KEY")?,
    )?;
    client.base = format!("http://127.0.0.1:{port}/api");
    client.isolated = true;
    let root = tempfile::tempdir()?;
    let src = tempfile::tempdir()?;
    let media = tempfile::tempdir()?;
    let path = dunce::canonicalize(src.path())?;
    let total = if motion {
        let inputs = std::path::PathBuf::from(std::env::var("MUFFIN_SYNTHETIC_MOTION")?);
        if collision {
            for name in ["other.jpg", "other.mov"] {
                std::fs::copy(inputs.join("collision").join(name), path.join(name))?;
            }
            1
        } else {
            for name in [
                "paired.jpg",
                "paired.mov",
                "heic.heic",
                "heic.mov",
                "huawei.jpg",
                "huawei.mp4",
                "apple.jpg",
                "apple.mov",
                "13.jpg",
                "14.jpg",
            ] {
                std::fs::copy(inputs.join("selected").join(name), path.join(name))?;
            }
            6
        }
    } else {
        let video = std::env::var("MUFFIN_SYNTHETIC_CLIP")?;
        std::fs::copy(video, path.join("clip.mp4"))?;
        let img =
            image::RgbImage::from_fn(96, 64, |x, y| image::Rgb([x as u8, y as u8, (x + y) as u8]));
        img.save(path.join("still.jpg"))?;
        let mut total = 2;
        if let Some(extra) = std::env::var_os("MUFFIN_SYNTHETIC_FORMATS") {
            for (name, destination) in [
                ("ordinary.heic", "camera.heic"),
                ("ordinary.mov", "video.mov"),
            ] {
                std::fs::copy(
                    std::path::Path::new(&extra).join(name),
                    path.join(destination),
                )?;
            }
            img.save(path.join("ordinary.png"))?;
            total += 3;
        }
        total
    };
    let mut cat = Catalog::create(root.path(), media.path())?;
    let batch = cat
        .inventory_source(&id(), &path, &Default::default())?
        .batch_id;
    cat.start_import(&id(), &batch, &path)?;
    cat.assemble(&batch)?;
    let assets = cat.matching(&Query::default())?;
    assert_eq!(
        assets.len(),
        total,
        "roles: {:?}",
        assets
            .iter()
            .map(|a| (
                &a.state,
                a.members
                    .iter()
                    .map(|m| (&m.name, &m.role))
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>()
    );
    for mut a in assets {
        if motion && a.state != "complete" {
            a = cat.revise_assets(
                &id(),
                &[Revision {
                    asset_id: a.asset_id,
                    asset_rev: a.asset_rev,
                    decision_rev: a.decision_rev,
                }],
            )?;
        }
        cat.apply_decision(
            &id(),
            &[Change {
                asset_id: a.asset_id,
                asset_rev: a.asset_rev,
                decision_rev: a.decision_rev,
                action: "select".into(),
                rating: None,
            }],
        )?;
    }
    let selected = cat
        .matching(&Query::default())?
        .into_iter()
        .map(|a| Revision {
            asset_id: a.asset_id,
            asset_rev: a.asset_rev,
            decision_rev: a.decision_rev,
        })
        .collect::<Vec<_>>();
    let binding = cat.bind_publication("bind", &mut client)?;
    assert!(binding.probe.permissions_ok);
    assert_eq!(binding.probe.version, "4.0.0");
    let target = std::env::var("MUFFIN_TEST_IMMICH_ALBUM")?;
    let album = binding
        .probe
        .albums
        .iter()
        .find(|a| a.id == target && a.name.starts_with("Muffin-QA-") && a.private)
        .context("expected test album")?;
    for n in 0..2 {
        let preview = cat.plan_publish(&id(), &binding.binding_rev, &album.id, &selected, 900)?;
        assert_eq!(preview.items.len(), total);
        for item in &preview.items {
            ensure!(item.blocked.is_none(), "blocked {:?}", item.blocked);
        }
        if motion && !collision {
            for (kind, count) in [(Kind::Live, 3), (Kind::Huawei, 1), (Kind::Embedded, 2)] {
                assert_eq!(
                    preview
                        .items
                        .iter()
                        .filter(|item| item.kind.as_ref() == Some(&kind))
                        .count(),
                    count
                );
            }
            assert_eq!(
                preview
                    .items
                    .iter()
                    .flat_map(|c| &c.parts)
                    .filter(|p| p.publication_cid.is_some())
                    .count(),
                2
            );
            for item in &preview.items {
                assert!(supported_motion(item.kind.as_ref().unwrap(), &item.parts));
            }
        }
        cat.commit_publish(&id(), &preview.plan_id, &preview.digest)?;
        let mut verified = 0;
        for _ in 0..150 {
            let result = cat.advance_publication(&preview.plan_id, &mut client)?;
            let states = result
                .items
                .iter()
                .map(|s| (&s.state, &s.reason))
                .collect::<Vec<_>>();
            eprintln!("round {n} {states:?}");
            if collision {
                assert_eq!(states[0].0, "needs_review");
                return Ok(());
            }
            if n == 1 {
                assert!(states
                    .iter()
                    .all(|(s, _)| !matches!(s.as_str(), "motion" | "upload")));
            }
            ensure!(
                !states
                    .iter()
                    .any(|(s, _)| matches!(s.as_str(), "needs_review" | "blocked" | "cancelled")),
                "publication requires reconciliation"
            );
            verified = states
                .iter()
                .filter(|(s, _)| s.as_str() == "verified")
                .count();
            if verified == total {
                if motion {
                    assert!(result.items.iter().all(|s| s.remote_id.is_some()
                        && s.motion_id.is_some()
                        && s.checked_at.is_some()));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        assert_eq!(verified, total);
    }
    Ok(())
}
