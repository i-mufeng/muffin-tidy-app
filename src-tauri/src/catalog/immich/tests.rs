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
    let mut cat = Catalog::create(root.path(), media.path())?;
    let batch = cat
        .inventory_source(&id(), &path, &Default::default())?
        .batch_id;
    cat.start_import(&id(), &batch, &path)?;
    cat.assemble(&batch)?;
    let assets = cat.matching(&Query::default())?;
    assert_eq!(assets.len(), total);
    for a in assets {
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
        cat.commit_publish(&id(), &preview.plan_id, &preview.digest)?;
        let mut verified = 0;
        for _ in 0..40 {
            let result = cat.advance_publication(&preview.plan_id, &mut client)?;
            let states = result
                .items
                .iter()
                .map(|s| (&s.state, &s.reason))
                .collect::<Vec<_>>();
            eprintln!("round {n} {states:?}");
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
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        assert_eq!(verified, total);
    }
    Ok(())
}
