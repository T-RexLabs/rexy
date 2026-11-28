use crate::app::Server;
use rexy_protocol::windows_local::Listener;
use std::{
    io::{self, BufReader, BufWriter},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const MAX_PEERS: usize = 16;

pub(super) fn serve(
    listener: &Listener,
    server: &Arc<Mutex<Server>>,
    stop: &Arc<AtomicBool>,
) -> io::Result<()> {
    let signal_stop = Arc::clone(stop);
    ctrlc::set_handler(move || signal_stop.store(true, Ordering::Relaxed))
        .map_err(io::Error::other)?;
    let mut peers = Vec::new();
    let result = serve_until_stopped(listener, server, stop, &mut peers);
    stop.store(true, Ordering::Relaxed);
    for peer in peers {
        let _ = peer.join();
    }
    result
}

fn serve_until_stopped(
    listener: &Listener,
    server: &Arc<Mutex<Server>>,
    stop: &Arc<AtomicBool>,
    peers: &mut Vec<JoinHandle<()>>,
) -> io::Result<()> {
    while !stop.load(Ordering::Relaxed) {
        let mut index = 0;
        while index < peers.len() {
            if peers[index].is_finished() {
                let _ = peers.swap_remove(index).join();
            } else {
                index += 1;
            }
        }
        match listener.accept(Arc::clone(stop)) {
            Ok(pipe) if peers.len() < MAX_PEERS => {
                let output = pipe.clone();
                let server = Arc::clone(server);
                let peer = thread::Builder::new()
                    .name("rexy-client".into())
                    .spawn(move || {
                        let _ = Server::serve(
                            &server,
                            &mut BufReader::new(pipe),
                            &mut BufWriter::new(output),
                        );
                    })?;
                peers.push(peer);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
