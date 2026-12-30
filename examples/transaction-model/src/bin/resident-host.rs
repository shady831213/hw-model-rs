//! Native control program. The Guest init uses the same line protocol.
use std::{
    env,
    io::{self, Read},
    thread,
    time::Duration,
};
use transaction_model::host::{Backend, Host};

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);
    let profile = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let backend = match args.next().as_deref() {
        Some("async") => Backend::Deferred(Duration::from_millis(2)),
        None => Backend::Local,
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let mut host = Host::open(&profile, backend)?;
    println!("READY");
    let mut input = io::stdin();
    loop {
        let mut buf = [0; 1];
        input.read_exact(&mut buf)?;
        if buf[0] == b'Q' {
            return Ok(());
        }
        if buf[0] == b'G' {
            let mut bytes = [0; 8];
            input.read_exact(&mut bytes)?;
            host.start(u64::from_le_bytes(bytes))?;
            while host.snapshot()?.busy {
                thread::sleep(Duration::from_millis(1));
            }
        } else if buf[0] != b'V' {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let v = host.snapshot()?;
        println!(
            "STATE {} {} {} {} {}",
            v.completed, v.local, v.remote, v.inbox, v.served
        );
    }
}
