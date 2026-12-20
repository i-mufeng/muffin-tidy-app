//! Local only. Unlike review requests this may include cloud-excluded assets.
//! These pictures are never accepted by the review bridge.
use super::*;
use crate::vision::{derivative, frames, verified_live};
use std::fs::File;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Inputs {
    still: (PathBuf, String),
    clip: Option<(PathBuf, String)>,
}
impl Inputs {
    pub(super) fn resolve(c: &Catalog, r: &Revision) -> Result<Self> {
        let a = c.asset(&r.asset_id)?;
        ensure!(
            a.asset_rev == r.asset_rev && a.decision_rev == r.decision_rev,
            "盲评版本过期"
        );
        let (video, embedded) = motion::review_file(c, &r.asset_id, r.asset_rev)?;
        let m = a
            .members
            .iter()
            .find(|m| matches!(m.role.as_str(), "still" | "embedded"))
            .context("没有动态封面")?;
        let clip = a
            .members
            .iter()
            .find(|m| m.file_id == video)
            .context("配对视频已变化")?;
        ensure!(
            (matches!(m.ext.as_str(), "jpg" | "jpeg")
                || (m.ext == "heic" && !embedded && clip.ext == "mov"))
                && (embedded == (m.file_id == video)),
            "动态格式不支持"
        );
        let info = |id: &str| -> Result<_> { Ok((c.file_path(id)?, c.file_digest(id)?)) };
        Ok(Self {
            still: info(&m.file_id)?,
            clip: if embedded { None } else { Some(info(&video)?) },
        })
    }
    pub(super) fn lock(&self) -> Result<(File, Option<File>)> {
        Ok((
            derivative::verify(&self.still.0, &self.still.1, &|| true)?,
            self.clip
                .as_ref()
                .map(|(p, d)| verified_live(p, d, 128 * 1024 * 1024, &|| true))
                .transpose()?,
        ))
    }
}
fn resolve(req: &Value) -> Result<Inputs> {
    let reg = state()?;
    let cat = &reg.session(req)?.catalog;
    let trial_id = field(req, "trial_id")?;
    let group_id = field(req, "group_id")?;
    let r: Revision = value(req, "member")?;
    ensure!(
        r.asset_id == field(req, "asset_id")? && r.asset_rev == value::<i64>(req, "asset_rev")?,
        "预览身份不一致"
    );
    ensure!(
        cat.trial_list()?.iter().any(|t| t.motion
            && t.trial_id == trial_id
            && matches!(t.state.as_str(), "open" | "sealed")
            && t.groups
                .iter()
                .any(|g| g.group_id == group_id && !g.blocked && g.members.contains(&r))),
        "动态盲评组不可用"
    );
    Inputs::resolve(cat, &r)
}

pub(super) fn preview(req: &Value) -> Result<Value> {
    let input = resolve(req)?;
    let _permit = ImagePermit::acquire();
    let (mut main, mut video) = input.lock()?;
    let live = || state().is_ok_and(|reg| reg.session(req).is_ok());
    let cover = derivative::from_file(&mut main, &input.still.0, &live)?;
    let bytes = motion::review_bytes(
        video.as_mut().unwrap_or(&mut main),
        input.clip.is_none(),
        &live,
    )?;
    let mut images = vec![base64_jpeg(cover.jpeg.to_vec())];
    for frame in frames::extract(&bytes, &live)? {
        images.push(base64_jpeg(
            derivative::encode(&frame.pixels)?.jpeg.to_vec(),
        ));
    }
    ensure!(input == resolve(req)?, "复核时文件已变化");
    let mut reg = state()?;
    reg.session(req)?;
    reg.current
        .as_mut()
        .context("图库已关闭")?
        .blind
        .remember(req, Viewed::Motion(input))?;
    Ok(json!(images))
}
