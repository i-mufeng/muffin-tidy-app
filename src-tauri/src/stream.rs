//! 两种视频协议共享范围读取，动态照片以嵌入的 MP4 起点作为字节零点。
use crate::livephoto;
use http_range::HttpRange;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use tauri::http::{header, Method, Request, Response};

const MAX_CHUNK: u64 = 2 * 1024 * 1024;

pub(crate) fn empty(code: u16) -> Response<Vec<u8>> {
    Response::builder().status(code).body(Vec::new()).unwrap()
}

pub(crate) fn mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "mpeg" | "mpg" | "mpe" => "video/mpeg",
        "mts" | "m2ts" => "video/mp2t",
        "3gp" => "video/3gpp",
        "3g2" => "video/3gpp2",
        "flv" => "video/x-flv",
        _ => "video/mp4",
    }
}

pub fn serve(req: Request<Vec<u8>>, embedded: bool, responder: tauri::UriSchemeResponder) {
    tauri::async_runtime::spawn_blocking(move || {
        let result = handle(&req, embedded).unwrap_or_else(empty);
        responder.respond(result);
    });
}

fn handle(req: &Request<Vec<u8>>, embedded: bool) -> Result<Response<Vec<u8>>, u16> {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return Err(405);
    }
    let encoded = req.uri().path().strip_prefix('/').ok_or(400u16)?;
    let decoded = urlencoding::decode(encoded).map_err(|_| 400u16)?;
    let path = Path::new(decoded.as_ref());
    let snapshot = crate::current_media(path, Some(embedded)).ok_or(403u16)?;
    let mut file = File::open(path).map_err(|_| 404u16)?;
    let end = file.metadata().map_err(|_| 500u16)?.len();
    let len = if embedded {
        livephoto::motion_photo_offset_in(&mut file).ok_or(404u16)?
    } else {
        end
    };
    let base = end.checked_sub(len).ok_or(416u16)?;
    let content_type = if embedded { "video/mp4" } else { mime(path) };
    let response = read_slice(req, &mut file, base, len, content_type).map_err(|_| 500u16)?;
    if !snapshot.still_authorized() {
        return Err(403);
    }
    Ok(response)
}

pub(crate) fn read_slice(
    req: &Request<Vec<u8>>,
    file: &mut File,
    base: u64,
    len: u64,
    mime: &str,
) -> std::io::Result<Response<Vec<u8>>> {
    let response = Response::builder()
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, mime)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store");
    if req.method() == Method::HEAD {
        return Ok(response
            .header(header::CONTENT_LENGTH, len)
            .body(Vec::new())
            .unwrap());
    }
    let range = req.headers().get(header::RANGE);
    let (start, length) = if let Some(value) = range {
        let ranges = if value.as_bytes().contains(&b',')
            || req.headers().get_all(header::RANGE).iter().count() > 1
        {
            Vec::new()
        } else {
            HttpRange::parse_bytes(value.as_bytes(), len).unwrap_or_default()
        };
        match ranges.as_slice() {
            [r] if r.start < len && r.length > 0 => (r.start, r.length.min(MAX_CHUNK)),
            _ => {
                return Ok(response
                    .status(416)
                    .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                    .body(Vec::new())
                    .unwrap())
            }
        }
    } else {
        (0, len.min(MAX_CHUNK))
    };
    let response = if range.is_some() || length < len {
        response.status(206).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{len}", start + length - 1),
        )
    } else {
        response
    };
    file.seek(SeekFrom::Start(base + start))?;
    let mut data = vec![0; length as usize];
    file.read_exact(&mut data)?;
    Ok(response
        .header(header::CONTENT_LENGTH, length)
        .body(data)
        .unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn embedded_seek_and_suffix_never_include_the_still_image() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"JPEG123456789").unwrap();
        for (range, expected) in [
            ("bytes=0-2", "123"),
            ("bytes=-4", "6789"),
            ("bytes=6-", "789"),
        ] {
            let request = Request::builder()
                .header("Range", range)
                .body(vec![])
                .unwrap();
            let res = read_slice(&request, &mut file, 4, 9, "video/mp4").unwrap();
            assert_eq!(res.status(), 206);
            assert_eq!(res.body(), expected.as_bytes());
            assert_eq!(res.headers()["Content-Length"], expected.len().to_string());
        }
        for invalid in [
            "bytes=9-",
            "bytes=0-1,7-8",
            "bytes=0-1,9-",
            "bytes=-0",
            "bytes=4-3",
            "wrong",
        ] {
            let req = Request::builder()
                .header("Range", invalid)
                .body(vec![])
                .unwrap();
            let res = read_slice(&req, &mut file, 4, 9, "video/mp4").unwrap();
            assert_eq!(res.status(), 416);
            assert_eq!(res.headers()["Content-Range"], "bytes */9");
        }
    }
    #[test]
    fn large_video_requests_are_bounded_and_head_is_empty() {
        let mut file = tempfile::tempfile().unwrap();
        let size = 1u64 << 34;
        // HEAD 只读长度，首个 GET 只读第一块。避免 Windows 测试机预分配 16 GiB。
        file.set_len(MAX_CHUNK).unwrap();
        let head = Request::builder().method("HEAD").body(vec![]).unwrap();
        let res = read_slice(&head, &mut file, 0, size, "video/mp4").unwrap();
        assert_eq!(res.headers()["Content-Length"], size.to_string());
        assert!(res.body().is_empty());
        let res = read_slice(&Request::default(), &mut file, 0, size, "video/mp4").unwrap();
        assert_eq!(res.status(), 206);
        assert_eq!(res.body().len(), MAX_CHUNK as usize);
        let req = Request::builder()
            .uri("http://mtidy-video.localhost/unscanned.mp4")
            .body(vec![])
            .unwrap();
        assert_eq!(handle(&req, false).unwrap_err(), 403);
    }
}
