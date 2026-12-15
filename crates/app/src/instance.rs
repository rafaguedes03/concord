//! Instância única: abrir o app de novo traz a janela que já está aberta.
//!
//! A primeira instância escuta numa porta local; as seguintes avisam por ela e saem.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

use crate::app::{AppEvent, Notifier};

const PORT: u16 = 47_219;
const MAGIC: &[u8] = b"concord:show\n";

/// `true` se esta é a primeira instância (e passa a escutar as próximas).
/// `false` se outra já estava aberta (ela foi avisada para aparecer).
/// Com `wait` (reaberto por uma atualização), espera a versão antiga fechar.
pub fn acquire(notifier: &Notifier, wait: bool) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, PORT));
    let deadline = std::time::Instant::now() + Duration::from_secs(if wait { 15 } else { 0 });
    let mut bound = TcpListener::bind(addr);
    while bound.is_err() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        bound = TcpListener::bind(addr);
    }
    match bound {
        Ok(listener) => {
            let notifier = notifier.clone();
            std::thread::Builder::new()
                .name("concord-instance".into())
                .spawn(move || {
                    for mut stream in listener.incoming().flatten() {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                        let mut buf = [0u8; 32];
                        if let Ok(n) = stream.read(&mut buf)
                            && &buf[..n] == MAGIC
                        {
                            notifier.send(AppEvent::ShowWindow);
                        }
                    }
                })
                .is_ok()
        }
        Err(_) => {
            // Porta ocupada: avisa a instância aberta. Se ninguém responder
            // (outro programa usando a porta), abre normalmente.
            match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
                Ok(mut stream) => stream.write_all(MAGIC).is_err(),
                Err(_) => true,
            }
        }
    }
}
