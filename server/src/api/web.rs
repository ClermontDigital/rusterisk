//! The web GUI. Its files are read once, at start, and looked up by name, so no request can lead
//! to any other file.

use std::{collections::HashMap, fs, io, path::Path};

use axum::{
    body::Bytes,
    extract::{self, State},
    http::{
        StatusCode,
        header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};

use super::{AppState, error::ApiError};

/// Only files of this site, and nothing written into the page itself. A form is never sent by the
/// browser: if the script failed to load, that would put a password into the address. The script
/// fetches a recording and hands it to the player, because a player cannot send a link's key.
const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    img-src 'self'; font-src 'self'; connect-src 'self'; media-src blob:; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'";

/// The build puts a hash of the contents into these names, so they never change.
const FOREVER: &str = "public, max-age=31536000, immutable";

struct File {
    kind: &'static str,
    /// Shared, because every request gets the same.
    contents: Bytes,
}

/// The files of the GUI, or none when it is off.
#[derive(Default)]
pub struct WebFiles {
    page: Option<File>,
    icon: Option<File>,
    assets: HashMap<String, File>,
}

impl WebFiles {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let mut assets = HashMap::new();
        for entry in fs::read_dir(dir.join("assets"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            assets.insert(name, read(&entry.path())?);
        }
        Ok(Self {
            page: Some(read(&dir.join("index.html"))?),
            icon: Some(read(&dir.join("icon.svg"))?),
            assets,
        })
    }
}

fn read(path: &Path) -> io::Result<File> {
    let kind = match path.extension().and_then(|extension| extension.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        _ => {
            let message = format!("{} is not a kind of file the GUI uses", path.display());
            return Err(io::Error::new(io::ErrorKind::InvalidData, message));
        }
    };
    let contents = fs::read(path)?.into();
    Ok(File { kind, contents })
}

/// Every page is the same file. Its script reads the address and shows what belongs there.
pub async fn page(State(state): State<AppState>) -> Response {
    let Some(page) = &state.web.page else {
        return ApiError::new(
            StatusCode::NOT_FOUND,
            "gui_off",
            "The web pages are off. The server's log says why when it starts.",
        )
        .into_response();
    };
    let headers = [
        (CONTENT_TYPE, page.kind),
        (CONTENT_SECURITY_POLICY, PAGE_POLICY),
    ];
    (headers, page.contents.clone()).into_response()
}

pub async fn icon(State(state): State<AppState>) -> Response {
    match &state.web.icon {
        Some(icon) => ([(CONTENT_TYPE, icon.kind)], icon.contents.clone()).into_response(),
        None => ApiError::NOT_FOUND.into_response(),
    }
}

pub async fn asset(
    State(state): State<AppState>,
    extract::Path(name): extract::Path<String>,
) -> Response {
    let Some(file) = state.web.assets.get(&name) else {
        return ApiError::NOT_FOUND.into_response();
    };
    let headers = [(CONTENT_TYPE, file.kind), (CACHE_CONTROL, FOREVER)];
    (headers, file.contents.clone()).into_response()
}
