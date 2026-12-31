//! The address of the relay. Only this computer is accepted.

use std::fmt;

use reqwest::Url;

/// Why an address is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayUrlError {
    /// Not a URL of the form `http://host[:port]`.
    Invalid,
    /// The host is not `localhost`, `127.0.0.1` or `[::1]`.
    NotLoopback,
}

impl fmt::Display for RelayUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "the relay address has to be http://host[:port]",
            Self::NotLoopback => "the development relay has to be on this computer",
        })
    }
}

impl std::error::Error for RelayUrlError {}

/// The address of a relay on this computer, such as `http://127.0.0.1:8787`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayUrl {
    /// `host[:port]`.
    authority: String,
}

impl RelayUrl {
    /// Reads `text` as a URL (not by how it begins) and accepts `http` on a loopback host, without
    /// user name, path, query or fragment.
    pub fn parse(text: &str) -> Result<Self, RelayUrlError> {
        let url = Url::parse(text.trim()).map_err(|_| RelayUrlError::Invalid)?;
        let plain = url.scheme() == "http"
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none();
        if !plain {
            return Err(RelayUrlError::Invalid);
        }
        let host = url.host_str().ok_or(RelayUrlError::Invalid)?;
        if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
            return Err(RelayUrlError::NotLoopback);
        }
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        Ok(Self { authority })
    }

    pub(crate) fn rooms(&self) -> String {
        format!("http://{}/rooms", self.authority)
    }

    /// `room` has to be letters and digits only (see [`is_room_id`]).
    pub(crate) fn socket(&self, room: &str) -> String {
        format!("ws://{}/rooms/{room}/ws", self.authority)
    }
}

/// Whether `id` can be put in the path of a URL as it is.
pub(crate) fn is_room_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_is_accepted() {
        for (text, rooms) in [
            ("http://127.0.0.1:8787", "http://127.0.0.1:8787/rooms"),
            ("http://localhost:8787/", "http://localhost:8787/rooms"),
            (" HTTP://LocalHost:1 ", "http://localhost:1/rooms"),
            ("http://[::1]:8787", "http://[::1]:8787/rooms"),
            ("http://127.0.0.1", "http://127.0.0.1/rooms"),
        ] {
            assert_eq!(RelayUrl::parse(text).unwrap().rooms(), rooms, "{text}");
        }
        for text in [
            "http://example.com",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com",
            "http://192.168.0.2:8787",
            "http://0.0.0.0:8787",
            "http://[::]:8787",
            "http://localhost.:8787",
        ] {
            assert_eq!(RelayUrl::parse(text), Err(RelayUrlError::NotLoopback), "{text}");
        }
        for text in [
            "",
            "localhost:8787",
            "127.0.0.1",
            "ws://127.0.0.1:8787",
            "https://127.0.0.1:8787",
            "http://user@127.0.0.1",
            "http://localhost@example.com",
            "http://example.com\\@localhost",
            "http://127.0.0.1/path",
            "http://127.0.0.1/?a=1",
            "http://127.0.0.1/#a",
        ] {
            assert_eq!(RelayUrl::parse(text), Err(RelayUrlError::Invalid), "{text}");
        }
    }
}
