//! Network types, named in a signature only.
#![allow(clippy::disallowed_types, reason = "a type name in a signature")]

/// Tells whether a connection is there.
pub fn connected(stream: Option<&std::net::TcpStream>) -> bool {
    stream.is_some()
}
