//! `tls::listen` — descriptor entry (native OS-seam).

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage,
};
use crate::types::ParameterType;

const INTRO: &str = r#"Bind a local port and load a server certificate to terminate TLS."#;
const DESC: &str = r#"`listen` binds a local TCP endpoint and loads a server TLS identity so a program
can *terminate* TLS: accept encrypted inbound connections, present a server
certificate that clients validate, and exchange application data. It returns a
`Listener` resource that `tls::accept` draws connections from. It is the
server-side counterpart to the client's `tls::connect`.

The endpoint is resolved and bound exactly as `tcp::listen` does. An empty
`host` (or `"0.0.0.0"`) binds all local interfaces; any other value binds the
matching address. The listening socket is created with the address-reuse option
set, so a restarted server can re-bind a recently used port. Port `0` asks the OS
to choose a free port, which `tls::localAddress` on the returned `Listener` then
reports — the race-free way to bind.

The optional `backlog` hints the size of the kernel's pending-connection queue
and defaults to `128`, the same as `tcp::listen`, so a plaintext and a TLS
listener written the same way queue the same depth. On macOS `backlog` is
accepted for signature parity but ignored: the listener holds up to 16
connections that `tls::accept` has not yet taken, and closes any connection
that arrives while 16 are waiting, so that client sees the connection closed at
once and can retry.

`certPath` and `keyPath` are filesystem paths to PEM files: the certificate
chain (leaf certificate first, followed by any intermediates) and the matching
private key. The pair is loaded once, when the listener is created, into a
**server TLS context** that every accepted connection reuses. A cert or key that
cannot be read or does not parse raises `ErrTlsFailed`, and the listening socket
is closed before the error is returned.

A cert and key that parse but do not belong together are NOT rejected here: no
backend verifies the pair while building the credential. The mismatch surfaces on
the first connection instead, as an `ErrTlsFailed` from `tls::accept`, with the
client reporting a bad certificate signature. Measured on macOS aarch64: listen
succeeds, accept raises `7-707-0008`, and `openssl s_client` reports
`tls_process_cert_verify: bad signature`.

**Supported keys, the same on every platform:** RSA of any size, and EC on the
P-256 or P-384 curve. Either may be in PKCS#8 (`-----BEGIN PRIVATE KEY-----`, what
a modern `openssl req` or `openssl genpkey` writes); RSA may also be traditional
PKCS#1 (`-----BEGIN RSA PRIVATE KEY-----`, what `openssl rsa -traditional`
writes) and EC may also be SEC1 (`-----BEGIN EC PRIVATE KEY-----`, what
`openssl ec` and `openssl ecparam -genkey` write; an `EC PARAMETERS` block before
the key is skipped). One file therefore serves every target, and no conversion step
is needed to move a server between them.

**Every other key type is refused**, with `ErrUnsupported`, on every platform:
P-521, RSA-PSS, Ed25519, Ed448, DSA and the rest. The error's message names the key file
and the supported set. These keys are refused because macOS and Windows cannot
both serve them. Linux could, but refuses them too, so that a server that starts
on one platform starts on all of them.

A file that is not a readable key at all raises `ErrTlsFailed`: one that is
missing, holds no private key (a certificate, say), or is not valid PEM. So does
a passphrase-protected key, because there is no way to unlock it here: the key
must be unencrypted.

**On Windows the program must run as a logged-in user.** The server's key is
kept in the user's key store while the listener is open, and removed when it
closes. The key store needs the user's profile loaded, which a logged-in session
provides. A program started some other way, such as a service with no loaded
profile or an ssh session while the user is not logged in, cannot listen.
`tls::listen` then raises `ErrTlsFailed` with a message that says so.

The `Listener` holds the server's TLS settings and every accepted `Socket`
shares them: closing an accepted socket leaves them intact,
which is released exactly once when the listener itself closes. The listener
presents its certificate but does not request or verify a client certificate
(no mutual TLS in this version)."#;
const EX: &str = r#"Terminate TLS on port 8443 with a self-signed certificate and echo one line:

```
IMPORT encoding
IMPORT tls
IMPORT io

FUNC main() AS Nothing
  RES server = tls::listen("127.0.0.1", 8443, "cert.pem", "key.pem")
  RES client = tls::accept(server)
  LET line = encoding::utf8Decode(tls::read(client, 4096))
  tls::write(client, "you said: " & line)
  tls::close(client)
  ' server closes itself when this scope ends
END FUNC
```"#;

use crate::codegen::engine::builder::{CodeBuilder, ValueResult};
use crate::codegen::registry::AbiCtx;

/// `abi_function` body for `tls::listen` — calls the shared `lower_tls_*_helper`
/// family dispatcher and finalizes.
pub(crate) fn lower_listen(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let (instructions, relocations, stack_size) =
        super::gen_shared::lower_tls_listen_helper(&symbol, ctx.platform_imports, ctx.platform)?;
    builder.instructions.extend(instructions);
    builder.relocations.extend(relocations);
    builder.stack_size = stack_size;
    Ok(super::gen_shared::void_result(ctx.call))
}

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "listen",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("String, Integer, String, String, Integer"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![
                Parameter {
                    name: "host",
                    desc: "The local address to bind. An empty string or `\"0.0.0.0\"` binds all interfaces; any other value binds the matching local address. An IPv6 literal (any host containing `:`) raises `ErrAddressInvalid`: addresses are IPv4. A host containing a NUL byte raises `ErrInvalidArgument`.",
                    aliases: &[],
                    ty: ParameterType::String,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "port",
                    desc: "The local TCP port to bind and listen on. `0` asks the OS to choose a free port, which `tls::localAddress` then reports. A port outside `0` to `65535` raises `ErrAddressInvalid`.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "certPath",
                    desc: "Filesystem path to a PEM file holding the server certificate chain, leaf certificate first. A path containing a NUL byte raises `ErrInvalidArgument`.",
                    aliases: &[],
                    ty: ParameterType::String,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "keyPath",
                    desc: "Filesystem path to an unencrypted PEM file holding the private key matching the leaf certificate: RSA (PKCS#8 `BEGIN PRIVATE KEY` or PKCS#1 `BEGIN RSA PRIVATE KEY`) or EC on P-256 or P-384 (PKCS#8 or SEC1 `BEGIN EC PRIVATE KEY`), on every platform. Any other key type raises `ErrUnsupported`. A path containing a NUL byte raises `ErrInvalidArgument`.",
                    aliases: &[],
                    ty: ParameterType::String,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "backlog",
                    desc: "Optional. A hint for the kernel pending-connection queue length. Defaults to `128`, matching `tcp::listen`. Ignored on macOS, where the listener holds up to 16 waiting connections and closes any more at once.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    // bug-525: the same constant `tcp::listen`'s code-layer
                    // padding reads. The two transports are documented as
                    // drop-in mirrors and now queue the same depth by default.
                    default: DefaultValue::Fill {
                        type_name: ParameterType::Integer,
                        expr: crate::codegen::builtins::net::DEFAULT_LISTEN_BACKLOG,
                    },
                },
            ],
            return_type: ParameterType::named(super::TLS_LISTENER_TYPE_ID),
            errors: vec![
                "ErrAddressInvalid",
                "ErrInvalidArgument",
                "ErrNetworkFailed",
                "ErrOutOfMemory",
                "ErrTlsFailed",
                "ErrUnsupported",
            ],
            // bug-864: the key is read and classified in MFBASIC
            // (`helper_server_key`), which then calls `listenKey` below.
            body: Body::Rewrite("__tls_listen"),
        }],
    });
    pkg.add_function(RegistryFunction {
        name: "listenKey",
        intro: "Bind a local port and load a server identity from an already-classified key.",
        desc: "The native half of `tls::listen` (bug-864): `__tls_listen` reads the key \
               file, decides whether it is a supported server key and re-encodes it; this \
               binds, loads the certificate, and imports the key into the OS TLS stack. \
               Internal: it decides nothing about the key beyond `keyKind = 0`, which \
               raises `ErrTlsFailed` where the key import would have.",
        example: "",
        expected_arguments: None,
        internal_only: true,
        implementations: vec![Implementation {
            params: vec![
                Parameter {
                    name: "host",
                    desc: "As `tls::listen`.",
                    aliases: &[],
                    ty: ParameterType::String,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "port",
                    desc: "As `tls::listen`.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "certPath",
                    desc: "As `tls::listen`.",
                    aliases: &[],
                    ty: ParameterType::String,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "keyKind",
                    desc: "`KEY_KIND_RSA` (1), `KEY_KIND_EC` (2), or 0 for a file that is not a readable key.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "pkcs8",
                    desc: "The key as a PKCS#8 `PrivateKeyInfo` (DER).",
                    aliases: &[],
                    ty: ParameterType::list_of(ParameterType::Byte),
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "legacy",
                    desc: "The key in its algorithm's own structure (DER): PKCS#1 for RSA, SEC1 with its `[0]` curve for EC.",
                    aliases: &[],
                    ty: ParameterType::list_of(ParameterType::Byte),
                    default: DefaultValue::None,
                },
                Parameter {
                    name: "backlog",
                    desc: "As `tls::listen`.",
                    aliases: &[],
                    ty: ParameterType::Integer,
                    default: DefaultValue::None,
                },
            ],
            return_type: ParameterType::named(super::TLS_LISTENER_TYPE_ID),
            errors: vec!["ErrAddressInvalid", "ErrInvalidArgument", "ErrNetworkFailed", "ErrOutOfMemory", "ErrTlsFailed"],
            body: Body::abi_function(lower_listen),
        }],
    });
}

/// `listenKey`'s `keyKind` for an RSA key, as `__tls_keyKind` returns it (2 is EC; 0 is
/// a file that is not a readable key). Only OpenSSL needs to tell the two apart.
pub(crate) const KEY_KIND_RSA: &str = "1";
