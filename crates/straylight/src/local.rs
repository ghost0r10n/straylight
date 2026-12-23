//! L'unico punto che usa connessioni di rete non Tor: sempre e solo 127.0.0.1.
#![allow(clippy::disallowed_methods)]
use std::net::Ipv4Addr;
use tokio::net::{TcpListener, TcpStream};

pub(crate) async fn connect(port: u16) -> std::io::Result<TcpStream> {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await
}
pub(crate) async fn listen(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}
