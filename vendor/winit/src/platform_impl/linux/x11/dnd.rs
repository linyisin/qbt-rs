// Modified by qbt-rs (https://github.com/linyisin/qbt-rs), 2027-01-02: links and text can be dropped
// too, not only files (as on Windows and macOS: drop_handler.rs, window_delegate.rs). They arrive as
// one DroppedFile whose path is the text. Every file name is decoded on its own, so that links keep
// their %-escapes. The action is "copy": browsers don't drop on a target that says "private".
// Licensed under Apache-2.0 like the rest of winit; this notice satisfies section 4(b).

use std::io;
use std::os::raw::*;
use std::path::{Path, PathBuf};
use std::str::Utf8Error;
use std::sync::Arc;

use percent_encoding::percent_decode;
use x11rb::protocol::xproto::{self, ConnectionExt};

use super::atoms::AtomName::None as DndNone;
use super::atoms::*;
use super::{util, CookieResultExt, X11Error, XConnection};

#[derive(Debug, Clone, Copy)]
pub enum DndState {
    Accepted,
    Rejected,
}

#[derive(Debug)]
pub enum DndDataParseError {
    EmptyData,
    InvalidUtf8(#[allow(dead_code)] Utf8Error),
    HostnameSpecified(#[allow(dead_code)] String),
    UnresolvablePath(#[allow(dead_code)] io::Error),
}

impl From<Utf8Error> for DndDataParseError {
    fn from(e: Utf8Error) -> Self {
        DndDataParseError::InvalidUtf8(e)
    }
}

impl From<io::Error> for DndDataParseError {
    fn from(e: io::Error) -> Self {
        DndDataParseError::UnresolvablePath(e)
    }
}

pub struct Dnd {
    xconn: Arc<XConnection>,
    // Populated by XdndEnter event handler
    pub version: Option<c_long>,
    pub type_list: Option<Vec<xproto::Atom>>,
    // The format the data is asked for in, populated by XdndPosition event handler
    pub format: Option<xproto::Atom>,
    // Populated by XdndPosition event handler
    pub source_window: Option<xproto::Window>,
    // Populated by SelectionNotify event handler (triggered by XdndPosition event handler)
    pub result: Option<Result<Vec<PathBuf>, DndDataParseError>>,
}

impl Dnd {
    pub fn new(xconn: Arc<XConnection>) -> Result<Self, X11Error> {
        Ok(Dnd { xconn, version: None, type_list: None, format: None, source_window: None, result: None })
    }

    pub fn reset(&mut self) {
        self.version = None;
        self.type_list = None;
        self.format = None;
        self.source_window = None;
        self.result = None;
    }

    /// The best of the formats the source offers: files and links, then text.
    pub fn choose_format(&self) -> Option<xproto::Atom> {
        let atoms = self.xconn.atoms();
        let offered = self.type_list.as_ref()?;
        [
            atoms[TextUriList],
            atoms[TextPlainUtf8],
            atoms[UTF8_STRING],
            atoms[TextPlain],
            xproto::Atom::from(xproto::AtomEnum::STRING),
        ]
        .into_iter()
        .find(|format| offered.contains(format))
    }

    pub unsafe fn send_status(
        &self,
        this_window: xproto::Window,
        target_window: xproto::Window,
        state: DndState,
    ) -> Result<(), X11Error> {
        let atoms = self.xconn.atoms();
        let (accepted, action) = match state {
            DndState::Accepted => (1, atoms[XdndActionCopy]),
            DndState::Rejected => (0, atoms[DndNone]),
        };
        self.xconn
            .send_client_msg(target_window, target_window, atoms[XdndStatus] as _, None, [
                this_window,
                accepted,
                0,
                0,
                action as _,
            ])?
            .ignore_error();

        Ok(())
    }

    pub unsafe fn send_finished(
        &self,
        this_window: xproto::Window,
        target_window: xproto::Window,
        state: DndState,
    ) -> Result<(), X11Error> {
        let atoms = self.xconn.atoms();
        let (accepted, action) = match state {
            DndState::Accepted => (1, atoms[XdndActionCopy]),
            DndState::Rejected => (0, atoms[DndNone]),
        };
        self.xconn
            .send_client_msg(target_window, target_window, atoms[XdndFinished] as _, None, [
                this_window,
                accepted,
                action as _,
                0,
                0,
            ])?
            .ignore_error();

        Ok(())
    }

    pub unsafe fn get_type_list(
        &self,
        source_window: xproto::Window,
    ) -> Result<Vec<xproto::Atom>, util::GetPropertyError> {
        let atoms = self.xconn.atoms();
        self.xconn.get_property(
            source_window,
            atoms[XdndTypeList],
            xproto::Atom::from(xproto::AtomEnum::ATOM),
        )
    }

    pub unsafe fn convert_selection(
        &self,
        window: xproto::Window,
        format: xproto::Atom,
        time: xproto::Timestamp,
    ) {
        let atoms = self.xconn.atoms();
        self.xconn
            .xcb_connection()
            .convert_selection(
                window,
                atoms[XdndSelection],
                format,
                atoms[XdndSelection],
                time,
            )
            .expect_then_ignore_error("Failed to send XdndSelection event")
    }

    pub unsafe fn read_data(
        &self,
        window: xproto::Window,
    ) -> Result<Vec<c_uchar>, util::GetPropertyError> {
        let atoms = self.xconn.atoms();
        let format = self.format.unwrap_or(atoms[TextUriList]);
        self.xconn.get_property(window, atoms[XdndSelection], format)
    }

    pub fn parse_data(&self, data: &[c_uchar]) -> Result<Vec<PathBuf>, DndDataParseError> {
        let uri_list = self.format == Some(self.xconn.atoms()[TextUriList]);
        if uri_list {
            parse_uri_list(data)
        } else {
            parse_text(data)
        }
    }
}

/// `text/uri-list` (RFC 2483): files become their path, other links are kept as they are.
fn parse_uri_list(data: &[u8]) -> Result<Vec<PathBuf>, DndDataParseError> {
    let mut path_list = Vec::new();
    for uri in data.split(|b| matches!(b, b'\r' | b'\n' | 0)).map(<[u8]>::trim_ascii) {
        if uri.is_empty() || uri.starts_with(b"#") {
            continue;
        }
        // The format is specified as protocol://host/path
        // However, it's typically simply protocol:///path
        let Some(path) = uri.strip_prefix(b"file://") else {
            path_list.push(PathBuf::from(std::str::from_utf8(uri)?));
            continue;
        };
        let path = percent_decode(path).decode_utf8()?;
        if !path.starts_with('/') {
            // A hostname is specified
            // Supporting this case is beyond the scope of my mental health
            return Err(DndDataParseError::HostnameSpecified(path.into_owned()));
        }
        path_list.push(Path::new(&*path).canonicalize()?);
    }
    if path_list.is_empty() {
        return Err(DndDataParseError::EmptyData);
    }
    Ok(path_list)
}

fn parse_text(data: &[u8]) -> Result<Vec<PathBuf>, DndDataParseError> {
    let text = std::str::from_utf8(data)?.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if text.is_empty() {
        return Err(DndDataParseError::EmptyData);
    }
    Ok(vec![PathBuf::from(text)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_keep_their_escapes_and_files_become_paths() {
        let file = std::env::temp_dir().join(format!("winit dnd {}", std::process::id()));
        std::fs::write(&file, "").unwrap();
        let list = format!(
            "# comment\r\nfile://{}\r\nmagnet:?xt=urn:btih:ab&dn=a%20b\r\n",
            file.to_str().unwrap().replace(' ', "%20")
        );
        let parsed = parse_uri_list(list.as_bytes());
        let canonical = file.canonicalize().unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(parsed.unwrap(), [canonical, "magnet:?xt=urn:btih:ab&dn=a%20b".into()]);
    }

    #[test]
    fn nothing_useful_is_an_error() {
        assert!(matches!(parse_uri_list(b"\r\n"), Err(DndDataParseError::EmptyData)));
        assert!(matches!(
            parse_uri_list(b"file://host/a"),
            Err(DndDataParseError::HostnameSpecified(_))
        ));
        assert!(matches!(parse_text(b" \n\0"), Err(DndDataParseError::EmptyData)));
        assert!(matches!(parse_text(b"\xff"), Err(DndDataParseError::InvalidUtf8(_))));
    }

    #[test]
    fn text_is_one_item() {
        assert_eq!(parse_text(b" magnet:?a\nhttps://b\n").unwrap(), [PathBuf::from("magnet:?a\nhttps://b")]);
    }
}
