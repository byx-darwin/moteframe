//! Generate isolated lab device/App credentials and answer an App challenge on stdin.
//! Files use `D(6) || K_device(16) || I_grant(16)` for the device and
//! `D(6) || I(16) || K_install(16)` for each App. All bytes are in protocol order.
#[cfg(unix)]
mod lab {
    use moteframe_wearable_protocol::{device_proof, installation_key};
    use std::env;
    use std::fs::{DirBuilder, File, OpenOptions};
    use std::io::{self, ErrorKind, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::Path;
    use zeroize::Zeroizing;

    fn invalid(s: &str) -> io::Error {
        io::Error::new(ErrorKind::InvalidInput, s)
    }

    fn save(path: &Path, fields: &[&[u8]]) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        for field in fields {
            file.write_all(field)?;
        }
        file.sync_all()
    }

    fn provision(directory: &Path) -> io::Result<()> {
        // Refuse an existing path, even an empty directory. A retry cannot replace keys.
        DirBuilder::new().mode(0o700).create(directory)?;
        let mut rng = File::open("/dev/urandom")?;
        let mut device = [0; 6];
        let mut root = Zeroizing::new([0; 16]);
        let mut allowed = [0; 16];
        let mut guest = [0; 16];
        rng.read_exact(&mut device)?;
        rng.read_exact(root.as_mut())?;
        rng.read_exact(&mut allowed)?;
        loop {
            rng.read_exact(&mut guest)?;
            if allowed != guest {
                break;
            }
        }
        for (file, id) in [("upgrade.app", allowed), ("ordinary.app", guest)] {
            let key = Zeroizing::new(installation_key(&root, &device, &id));
            save(&directory.join(file), &[&device, &id, key.as_ref()])?;
        }
        save(
            &directory.join("board.bin"),
            &[&device, root.as_ref(), &allowed],
        )
    }

    fn respond(path: &Path) -> io::Result<()> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() != 38 {
            return Err(invalid("expected a private 38-byte App credential"));
        }
        let mut credential = Zeroizing::new([0; 38]);
        let mut reader = file.take(38);
        reader.read_exact(credential.as_mut())?;
        let mut nonce = [0; 16];
        let mut input = io::stdin().lock();
        input.read_exact(&mut nonce)?;
        if input.read(&mut [0; 1])? != 0 {
            return Err(invalid("expected one 16-byte nonce"));
        }
        let bad = |_| invalid("invalid credential length");
        let device = credential[..6].try_into().map_err(bad)?;
        let installation = credential[6..22].try_into().map_err(bad)?;
        let key = credential[22..].try_into().map_err(bad)?;
        let proof = Zeroizing::new(device_proof(key, device, installation, &nonce));
        io::stdout().lock().write_all(proof.as_ref())
    }

    pub(super) fn run() -> io::Result<()> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        match args.as_slice() {
            [mode, path] if mode == "provision" => provision(Path::new(path)),
            [mode, path] if mode == "proof" => respond(Path::new(path)),
            _ => Err(invalid(
                "use provision NEW_PRIVATE_DIRECTORY or proof APP_FILE",
            )),
        }
    }
}

#[cfg(unix)]
fn main() -> std::io::Result<()> {
    lab::run()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("The lab provisioning tool requires Unix file permissions.");
    std::process::exit(2);
}
