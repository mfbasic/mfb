//! bug-864: `tls::listen` serves every supported server key, in every supported
//! encoding, and refuses every other key type with `ErrUnsupported` whose message
//! names the supported set — the same answer on every target.
//!
//! The supported set (owner ruling 2026-10-31, from the key matrix measured on
//! macOS, Linux and Windows) is RSA (PKCS#1 or PKCS#8) and EC on P-256 or P-384
//! (SEC1 or PKCS#8). Before the fix an EC PKCS#8 key — what `openssl req -newkey ec`
//! writes, and what Let's Encrypt issues — failed at listen with `ErrTlsFailed` on
//! macOS (`SecItemImport` cannot read it) while it served on Linux, and Linux served
//! P-521, RSA-PSS, Ed25519 and Ed448 keys that no macOS or Windows server can
//! present. Those four are refused everywhere now, decided from the key's structure
//! before any platform import. A file that is not a readable key at all keeps the
//! `ErrTlsFailed` it always raised.
//!
//! ## Why this is a Rust test and not an `rt-behavior` golden fixture
//!
//! A server needs a certificate and a private key per case, and a static golden
//! fixture cannot carry them (the certificate would expire, and committing a
//! private key is its own problem). The identities are generated here at run time
//! with the `openssl` CLI, exactly as the sibling `rt_tls_listen_host_validation.rs`
//! does.
//!
//! The client is Python's `ssl`, not MFB: a proof where our client and our server
//! agree with each other cannot tell a working TLS server from two matching bugs.
//!
//! macOS and Linux, matching the siblings: Windows has no dependable `openssl` CLI
//! to generate the keys, so the Schannel row is proven on the Windows box with the
//! same key set (the bug document records the run).

#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, OnceLock};
use std::time::Duration;

/// What the server writes once the handshake completes.
const PAYLOAD: &str = "key-format-ok";

/// `ErrUnsupported` and `ErrTlsFailed` as `toString(e.code)` prints them.
const ERR_UNSUPPORTED: &str = "77050007";
const ERR_TLS_FAILED: &str = "77070008";

/// What the refusal's message must say: the supported set, so the reader knows
/// which key to make instead.
const SUPPORTED_SET: &str = "supported: RSA (PKCS#1 or PKCS#8), EC P-256 or P-384 (SEC1 or PKCS#8)";

/// Wall-clock bound on each blocking interaction: it turns a hang into a named
/// failure, it is not a performance assertion. The server's own accept bound
/// (60 s, in the program) is under it.
const DEADLINE: Duration = Duration::from_secs(120);

fn have_openssl() -> bool {
    Command::new("openssl")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn openssl(args: &[&str]) -> bool {
    Command::new("openssl")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn openssl_ok(args: &[&str]) {
    assert!(openssl(args), "openssl {args:?} failed");
}

/// A self-signed `127.0.0.1` certificate over a fresh key made by `newkey`
/// (`openssl req -newkey` arguments), or `None` when this `openssl` cannot make
/// that key type (an OpenSSL older than 1.1.1 has no Ed448). The key file is what
/// `openssl req` writes: PKCS#8, `-----BEGIN PRIVATE KEY-----`.
fn identity(root: &Path, name: &str, newkey: &[&str]) -> Option<(PathBuf, PathBuf)> {
    let cert = root.join(format!("{name}.crt"));
    let key = root.join(format!("{name}.key"));
    let mut args = vec!["req", "-x509"];
    args.extend_from_slice(newkey);
    args.extend_from_slice(&[
        "-nodes",
        "-keyout",
        key.to_str().unwrap(),
        "-out",
        cert.to_str().unwrap(),
        "-days",
        "2",
        "-subj",
        "/CN=127.0.0.1",
        "-addext",
        "subjectAltName=IP:127.0.0.1",
        "-addext",
        "extendedKeyUsage=serverAuth",
    ]);
    if !openssl(&args) {
        return None;
    }
    assert_pem_header(&key, "-----BEGIN PRIVATE KEY-----");
    Some((cert, key))
}

/// The fixture must be the encoding its case names, or a pass proves nothing.
fn assert_pem_header(key: &Path, header: &str) {
    let text = fs::read_to_string(key).expect("read key");
    assert!(
        text.starts_with(header),
        "fixture {} should start with {header}, got {:?}",
        key.display(),
        text.lines().next()
    );
}

/// The same RSA key re-encoded as traditional PKCS#1. OpenSSL 3 needs
/// `-traditional`; OpenSSL 1.1 writes PKCS#1 by default and has no such flag.
fn to_pkcs1(key8: &Path) -> PathBuf {
    let out = key8.with_extension("pkcs1.key");
    let (k, o) = (key8.to_str().unwrap(), out.to_str().unwrap());
    if !openssl(&["rsa", "-traditional", "-in", k, "-out", o]) {
        openssl_ok(&["rsa", "-in", k, "-out", o]);
    }
    assert_pem_header(&out, "-----BEGIN RSA PRIVATE KEY-----");
    out
}

/// The same EC key re-encoded as SEC1 (`openssl ec` writes it on every version).
fn to_sec1(key8: &Path) -> PathBuf {
    let out = key8.with_extension("sec1.key");
    openssl_ok(&[
        "ec",
        "-in",
        key8.to_str().unwrap(),
        "-out",
        out.to_str().unwrap(),
    ]);
    assert_pem_header(&out, "-----BEGIN EC PRIVATE KEY-----");
    out
}

const SERVER: &str = r#"IMPORT io
IMPORT tls
IMPORT net
IMPORT os
IMPORT collections

FUNC main AS Integer
  LET args AS List OF String = os::args()
  LET cert AS String = collections::get(args, 0)
  LET key AS String = collections::get(args, 1)
  RES l AS tls::Listener = tls::listen("127.0.0.1", 0, cert, key) TRAP(e)
    io::print("listen ERR " & toString(e.code) & " " & e.message)
    RETURN 1
  END TRAP
  LET la AS net::Address = tls::localAddress(l)
  io::print("bound " & toString(la.port))
  RES c = tls::accept(l, 60000) TRAP(e)
    io::print("accept ERR " & toString(e.code))
    RETURN 2
  END TRAP
  tls::write(c, "key-format-ok")
  tls::close(c)
  RETURN 0
END FUNC
"#;

/// One server binary for every case: the cert and key paths are its arguments.
fn server_exe() -> &'static PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| common::build_project(&common::temp_project("tlskeyformats", SERVER)))
}

/// A one-shot TLS client: connect, handshake, return what the server sends (or
/// the error). Verification is off on purpose — the axis under test is whether
/// the server can present its key at all, not certificate trust.
const TLS_PEEK_CLIENT: &str = r#"
import socket, ssl, sys
port = int(sys.argv[1])
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.check_hostname = False
ctx.verify_mode = ssl.CERT_NONE
raw = socket.create_connection(("127.0.0.1", port), timeout=30)
s = ctx.wrap_socket(raw, server_hostname="127.0.0.1")
data = s.recv(64)
sys.stdout.write(data.decode(errors="replace"))
"#;

enum Outcome {
    /// `listen` returned and a real client completed a handshake and read the payload.
    Served,
    /// `listen` raised: the code and the message it printed.
    Refused(String, String),
}

fn run_server(cert: &Path, key: &Path) -> Outcome {
    let mut server = Command::new(server_exe())
        .arg(cert)
        .arg(key)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mfb tls server");
    let stdout = server.stdout.take().expect("server stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = match rx.recv_timeout(DEADLINE) {
        Ok(line) => line,
        Err(_) => {
            let _ = server.kill();
            panic!(
                "the TLS server printed nothing within {}s",
                DEADLINE.as_secs()
            );
        }
    };
    let line = line.trim().to_string();
    if let Some(rest) = line.strip_prefix("listen ERR ") {
        let _ = server.wait();
        let (code, message) = rest.split_once(' ').unwrap_or((rest, ""));
        return Outcome::Refused(code.to_string(), message.to_string());
    }
    let port = line
        .strip_prefix("bound ")
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or_else(|| {
            let _ = server.kill();
            panic!("unexpected first line from the TLS server: {line:?}")
        });
    let client = Command::new(common::python_exe())
        .args(["-c", TLS_PEEK_CLIENT, &port.to_string()])
        .output()
        .expect("run python TLS client");
    let status = server.wait().expect("wait server");
    let got = String::from_utf8_lossy(&client.stdout);
    assert!(
        got.contains(PAYLOAD),
        "no TLS exchange with key {}: client saw {got:?}, client stderr:\n{}\nserver exited {:?}",
        key.display(),
        String::from_utf8_lossy(&client.stderr),
        status.code(),
    );
    assert!(status.success(), "server exited {:?}", status.code());
    Outcome::Served
}

fn scratch(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_bug864_{tag}_{}", common::unique_nonce()));
    fs::create_dir_all(&root).expect("create temp root");
    root
}

fn assert_served(cert: &Path, key: &Path) {
    match run_server(cert, key) {
        Outcome::Served => {}
        Outcome::Refused(code, message) => panic!(
            "tls::listen refused supported key {} with {code} {message}",
            key.display()
        ),
    }
}

/// The key is refused at listen with `ErrUnsupported`, and the message names the
/// supported set.
fn assert_unsupported(cert: &Path, key: &Path) {
    match run_server(cert, key) {
        Outcome::Refused(code, message) => {
            assert_eq!(
                code,
                ERR_UNSUPPORTED,
                "an unsupported key {} must raise ErrUnsupported at listen, on every target \
                 (message: {message})",
                key.display()
            );
            assert!(
                message.contains(SUPPORTED_SET),
                "the ErrUnsupported message must name the supported keys; got {message:?}"
            );
        }
        Outcome::Served => panic!(
            "tls::listen served unsupported key {}; it must raise ErrUnsupported",
            key.display()
        ),
    }
}

macro_rules! skip_without_openssl {
    () => {
        if !have_openssl() {
            eprintln!("skipping: openssl CLI not available");
            return;
        }
    };
}

fn ec(curve: &str) -> [String; 4] {
    [
        "-newkey".into(),
        "ec".into(),
        "-pkeyopt".into(),
        format!("ec_paramgen_curve:{curve}"),
    ]
}

/// `identity` for the four `-newkey ec` arguments.
fn ec_identity(root: &Path, name: &str, curve: &str) -> (PathBuf, PathBuf) {
    let args = ec(curve);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    identity(root, name, &args).expect("openssl makes EC keys")
}

#[test]
fn serves_an_ec_p256_key_in_pkcs8_and_sec1() {
    skip_without_openssl!();
    let root = scratch("p256");
    let (cert, key) = ec_identity(&root, "p256", "P-256");
    assert_served(&cert, &key);
    assert_served(&cert, &to_sec1(&key));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn serves_an_ec_p384_key_in_pkcs8_and_sec1() {
    skip_without_openssl!();
    let root = scratch("p384");
    let (cert, key) = ec_identity(&root, "p384", "P-384");
    assert_served(&cert, &key);
    assert_served(&cert, &to_sec1(&key));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn serves_an_rsa_key_in_pkcs8_and_pkcs1() {
    skip_without_openssl!();
    let root = scratch("rsa");
    let (cert, key) = identity(&root, "rsa", &["-newkey", "rsa:2048"]).expect("RSA key");
    assert_served(&cert, &key);
    assert_served(&cert, &to_pkcs1(&key));
    let _ = fs::remove_dir_all(&root);
}

/// A key file that carries an `EC PARAMETERS` block before the key, as
/// `openssl ecparam -genkey` writes it: the key block is found past it.
#[test]
fn serves_an_ec_key_written_after_its_parameters() {
    skip_without_openssl!();
    let root = scratch("ecparam");
    let (cert, key) = ec_identity(&root, "p256", "P-256");
    let sec1 = fs::read_to_string(to_sec1(&key)).expect("read sec1");
    let params = root.join("p256.params");
    openssl_ok(&[
        "ecparam",
        "-name",
        "prime256v1",
        "-out",
        params.to_str().unwrap(),
    ]);
    let both = root.join("p256.both.key");
    let text = fs::read_to_string(&params).expect("read params") + &sec1;
    fs::write(&both, text).expect("write key");
    assert_served(&cert, &both);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_an_ec_p521_key_in_pkcs8_and_sec1_with_unsupported() {
    skip_without_openssl!();
    let root = scratch("p521");
    let (cert, key) = ec_identity(&root, "p521", "P-521");
    assert_unsupported(&cert, &key);
    assert_unsupported(&cert, &to_sec1(&key));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_an_ed25519_key_with_unsupported() {
    skip_without_openssl!();
    let root = scratch("ed25519");
    let (cert, key) = identity(&root, "ed25519", &["-newkey", "ed25519"]).expect("Ed25519 key");
    assert_unsupported(&cert, &key);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_an_ed448_key_with_unsupported() {
    skip_without_openssl!();
    let root = scratch("ed448");
    let Some((cert, key)) = identity(&root, "ed448", &["-newkey", "ed448"]) else {
        eprintln!("skipping: this openssl cannot make an Ed448 key");
        return;
    };
    assert_unsupported(&cert, &key);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_an_rsa_pss_key_with_unsupported() {
    skip_without_openssl!();
    let root = scratch("pss");
    let Some((cert, key)) = identity(
        &root,
        "pss",
        &["-newkey", "rsa-pss", "-pkeyopt", "rsa_keygen_bits:2048"],
    ) else {
        eprintln!("skipping: this openssl cannot make an RSA-PSS key");
        return;
    };
    assert_unsupported(&cert, &key);
    let _ = fs::remove_dir_all(&root);
}

/// Not a key the classifier can read — no key PEM block, an encrypted key, a missing
/// file — keeps the `ErrTlsFailed` `tls::listen` has always raised for it.
#[test]
fn a_file_that_is_not_a_readable_key_keeps_tls_failed() {
    skip_without_openssl!();
    let root = scratch("unreadable");
    let (cert, key) = ec_identity(&root, "p256", "P-256");
    let garbage = root.join("garbage.key");
    fs::write(&garbage, "not a key\n").expect("write garbage");
    let encrypted = root.join("encrypted.key");
    openssl_ok(&[
        "pkcs8",
        "-topk8",
        "-in",
        key.to_str().unwrap(),
        "-passout",
        "pass:x",
        "-out",
        encrypted.to_str().unwrap(),
    ]);
    assert_pem_header(&encrypted, "-----BEGIN ENCRYPTED PRIVATE KEY-----");
    for bad in [garbage, encrypted, root.join("missing.key"), cert.clone()] {
        match run_server(&cert, &bad) {
            Outcome::Refused(code, message) => assert_eq!(
                code,
                ERR_TLS_FAILED,
                "{} must keep raising ErrTlsFailed (message: {message})",
                bad.display()
            ),
            Outcome::Served => panic!("tls::listen served {}", bad.display()),
        }
    }
    let _ = fs::remove_dir_all(&root);
}

/// bug-1747: a certificate file that holds a private key (the swapped-arguments
/// mistake) raises `ErrTlsFailed` from `tls::listen` on every target. On macOS the
/// cert slot's `SecItemImport` reads a key PEM without complaint and hands back a
/// key, and `SecIdentityCreate` read that key as a certificate: the server died
/// with a signal inside Security.framework (it varied from run to run, and now and
/// then the call failed cleanly instead), so each key form runs several times.
#[test]
fn a_cert_file_that_holds_a_private_key_raises_tls_failed() {
    skip_without_openssl!();
    let root = scratch("keyascert");
    let (_, rsa8) = identity(&root, "rsa", &["-newkey", "rsa:2048"]).expect("RSA key");
    let (_, ec8) = ec_identity(&root, "p256", "P-256");
    for key in [to_pkcs1(&rsa8), rsa8, to_sec1(&ec8), ec8] {
        for _ in 0..5 {
            match run_server(&key, &key) {
                Outcome::Refused(code, message) => assert_eq!(
                    code,
                    ERR_TLS_FAILED,
                    "a key {} given as the certificate must raise ErrTlsFailed (message: {message})",
                    key.display()
                ),
                Outcome::Served => panic!("tls::listen served key {} as a certificate", key.display()),
            }
        }
    }
    let _ = fs::remove_dir_all(&root);
}
