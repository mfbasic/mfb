//! `__tls_listen` — the MFBASIC half of `tls::listen` (bug-864).
//!
//! `tls::listen` rewrites onto `__tls_listen`, which reads the key file, decides from
//! the key's structure whether it is a supported server key, re-encodes it into the
//! two forms the OS imports take, and hands everything to the internal native
//! `tls::listenKey`, which binds, loads the certificate and imports the key.
//!
//! The supported set (owner ruling 2026-10-31, from the key matrix measured on all
//! three targets) is RSA in PKCS#1 or PKCS#8 and EC on P-256 or P-384 in SEC1 or
//! PKCS#8. Every other key type a PEM can carry (P-521, RSA-PSS, Ed25519, Ed448, DSA,
//! ...) raises `ErrUnsupported` here, before any platform import, on every target.
//!
//! | input PEM label   | structure                  | kind (from the PKCS#8 algorithm) |
//! | ----------------- | -------------------------- | -------------------------------- |
//! | `PRIVATE KEY`     | PKCS#8 `PrivateKeyInfo`    | `rsaEncryption` -> 1, `id-ecPublicKey` on P-256/P-384 -> 2, else refused |
//! | `RSA PRIVATE KEY` | PKCS#1, wrapped to PKCS#8  | 1 |
//! | `EC PRIVATE KEY`  | SEC1, wrapped with its `[0]` curve | 2 on P-256/P-384, else refused |
//! | `ENCRYPTED PRIVATE KEY`, no key block, malformed DER | -- | 0: `listenKey` raises `ErrTlsFailed` |
//! | any other `... PRIVATE KEY` | -- | refused |
//!
//! The two forms `listenKey` receives: the PKCS#8 `PrivateKeyInfo` (Windows CNG's
//! `NCryptImportKey` blob) and the key in its algorithm's own structure, PKCS#1 or
//! SEC1 carrying the `[0]` curve (what macOS `SecItemImport` reads -- measured: it
//! refuses an EC PKCS#8 key and the PKCS#8 inner `ECPrivateKey`, which has no `[0]` --
//! and what OpenSSL decodes by type). Both re-encodings were checked byte-for-byte
//! against `openssl pkcs8 -topk8` / `openssl rsa -traditional` / `openssl ec` output.
//!
//! Gated on `listen`: a program that never listens carries none of it. Body
//! byte-significant (2-space indent -> `.ncode` columns); do not reformat.

use crate::codegen::registry::{HelperGate, RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"IMPORT tls
IMPORT fs
IMPORT bits
IMPORT collections
IMPORT strings

' tls::listen: read and classify the private key, then bind and load the identity.
' Which keys work is decided here, once, from the key's structure, for every target
' (bug-864): an OS import must never be what decides it, or one PEM serves on one
' target and fails on another. A key of a type outside the supported set raises
' ErrUnsupported naming that set. A file that is not a readable key (missing, not
' PEM, encrypted, malformed) reaches tls::listenKey with kind 0, which raises the
' ErrTlsFailed tls::listen has always raised for it, after the port check and the
' certificate load, in the order it always did.
FUNC __tls_listen(host AS String, port AS Integer, certPath AS String, keyPath AS String, backlog AS Integer) AS RES tls::Listener
  ' 77050002 is errorCode.ErrInvalidArgument (a literal, as below). The key is read
  ' here, not by the native half that refuses a NUL in host and certPath (bug-2583),
  ' and the read below folds every failure into an unreadable key: so the NUL is
  ' refused at entry, the same code and place as the other paths (bug-2590).
  IF strings::contains(keyPath, "\0") THEN
    FAIL error(77050002, "tls::listen keyPath contains a NUL byte")
  END IF
  LET pem AS List OF Byte = __tls_readKeyFile(keyPath)
  LET block AS List OF Integer = __tls_keyBlock(pem)
  MUT kind AS Integer = 0
  MUT pkcs8 AS List OF Byte = []
  MUT legacy AS List OF Byte = []
  MUT form AS Integer = 0
  IF len(block) = 3 THEN
    form = __tls_int(block, 0)
  END IF
  IF form = -1 THEN
    ' 77050007 is errorCode.ErrUnsupported, spelled as a literal because injected
    ' builtin source does not IMPORT errorCode.
    FAIL error(77050007, __tls_unsupportedMessage(keyPath))
  END IF
  IF form > 0 AND form <> 9 THEN
    pkcs8 = __tls_toPkcs8(form, __tls_base64(pem, __tls_int(block, 1), __tls_int(block, 2)))
    kind = __tls_keyKind(pkcs8)
    IF kind = -1 THEN
      FAIL error(77050007, __tls_unsupportedMessage(keyPath))
    END IF
    IF kind > 0 THEN
      legacy = __tls_toLegacy(kind, pkcs8)
    END IF
  END IF
  RETURN tls::listenKey(host, port, certPath, kind, pkcs8, legacy, backlog)
END FUNC

FUNC __tls_unsupportedMessage(keyPath AS String) AS String
  RETURN "TLS server key type not supported (" & keyPath & "); supported: RSA (PKCS#1 or PKCS#8), EC P-256 or P-384 (SEC1 or PKCS#8)"
END FUNC

' The key file's bytes, or an empty list when it cannot be read.
FUNC __tls_readKeyFile(path AS String) AS List OF Byte
  LET none AS List OF Byte = []
  LET bytes AS List OF Byte = fs::readBytes(path) TRAP(e)
    RETURN none
  END TRAP
  RETURN bytes
END FUNC

' The low eight bits of `v` as a Byte: every byte this file builds goes through here.
FUNC __tls_byte(v AS Integer) AS Byte
  RETURN toByte(bits::band(v, 255))
END FUNC

' The byte at `at` as an Integer, or -1 past either end.
FUNC __tls_at(b AS List OF Byte, at AS Integer) AS Integer
  IF at < 0 OR at >= len(b) THEN
    RETURN -1
  END IF
  RETURN toInteger(collections::getOr(b, at, __tls_byte(0)))
END FUNC

' The Integer at `at`, or -1 past either end.
FUNC __tls_int(values AS List OF Integer, at AS Integer) AS Integer
  RETURN collections::getOr(values, at, -1)
END FUNC

' `count` bytes of `b` from `start`, or [] when that runs past either end.
FUNC __tls_slice(b AS List OF Byte, start AS Integer, count AS Integer) AS List OF Byte
  LET none AS List OF Byte = []
  IF start < 0 OR count < 0 OR start + count > len(b) THEN
    RETURN none
  END IF
  RETURN collections::mid(b, start, count)
END FUNC

FUNC __tls_bytes(values AS List OF Integer) AS List OF Byte
  MUT out AS List OF Byte = []
  FOR EACH v IN values
    out = collections::append(out, __tls_byte(v))
  NEXT
  RETURN out
END FUNC

' Whether `b` holds `pattern` at `at`.
FUNC __tls_matches(b AS List OF Byte, at AS Integer, pattern AS List OF Byte) AS Boolean
  MUT j AS Integer = 0
  WHILE j < len(pattern)
    IF __tls_at(b, at + j) <> toInteger(collections::getOr(pattern, j, __tls_byte(0))) THEN
      RETURN FALSE
    END IF
    j = j + 1
  END WHILE
  RETURN TRUE
END FUNC

' Where `pattern` first occurs in `b` at or after `from`, or -1.
FUNC __tls_find(b AS List OF Byte, pattern AS List OF Byte, from AS Integer) AS Integer
  MUT i AS Integer = from
  WHILE i <= len(b) - len(pattern)
    IF __tls_matches(b, i, pattern) THEN
      RETURN i
    END IF
    i = i + 1
  END WHILE
  RETURN -1
END FUNC

' The first private-key PEM block of a key file (RFC 7468: a label ending in
' "PRIVATE KEY"; an "EC PARAMETERS" block may come first), as [form, bodyStart,
' bodyEnd], or [] when the file holds none. The label names the ASN.1 structure
' the body encodes: 8 = PKCS#8 PrivateKeyInfo, 1 = PKCS#1 RSAPrivateKey, 2 = SEC1
' ECPrivateKey, 9 = an encrypted PKCS#8 key (no passphrase can be given), -1 = a
' private key of any other kind.
FUNC __tls_keyBlock(pem AS List OF Byte) AS List OF Integer
  LET none AS List OF Integer = []
  LET dashes AS List OF Byte = strings::toBytes("-----")
  MUT at AS Integer = 0
  WHILE TRUE
    LET begin AS Integer = __tls_find(pem, strings::toBytes("-----BEGIN "), at)
    IF begin < 0 THEN
      RETURN none
    END IF
    LET labelStart AS Integer = begin + 11
    LET labelEnd AS Integer = __tls_find(pem, dashes, labelStart)
    IF labelEnd < 0 THEN
      RETURN none
    END IF
    LET label AS List OF Byte = __tls_slice(pem, labelStart, labelEnd - labelStart)
    LET tail AS List OF Byte = strings::toBytes("PRIVATE KEY")
    IF len(label) >= len(tail) AND __tls_matches(label, len(label) - len(tail), tail) THEN
      LET bodyStart AS Integer = labelEnd + 5
      LET endMarker AS List OF Byte = collections::append(collections::append(strings::toBytes("-----END "), label), dashes)
      LET bodyEnd AS Integer = __tls_find(pem, endMarker, bodyStart)
      IF bodyEnd < 0 THEN
        RETURN none
      END IF
      RETURN [__tls_labelForm(label), bodyStart, bodyEnd]
    END IF
    at = labelEnd + 5
  END WHILE
  RETURN none
END FUNC

FUNC __tls_labelForm(label AS List OF Byte) AS Integer
  IF __tls_isLabel(label, "PRIVATE KEY") THEN
    RETURN 8
  END IF
  IF __tls_isLabel(label, "RSA PRIVATE KEY") THEN
    RETURN 1
  END IF
  IF __tls_isLabel(label, "EC PRIVATE KEY") THEN
    RETURN 2
  END IF
  IF __tls_isLabel(label, "ENCRYPTED PRIVATE KEY") THEN
    RETURN 9
  END IF
  RETURN -1
END FUNC

FUNC __tls_isLabel(label AS List OF Byte, text AS String) AS Boolean
  LET want AS List OF Byte = strings::toBytes(text)
  RETURN len(label) = len(want) AND __tls_matches(label, 0, want)
END FUNC

' One base64 character's value; -2 for whitespace, -1 for anything else.
FUNC __tls_b64(c AS Integer) AS Integer
  IF c >= 65 AND c <= 90 THEN
    RETURN c - 65
  END IF
  IF c >= 97 AND c <= 122 THEN
    RETURN c - 71
  END IF
  IF c >= 48 AND c <= 57 THEN
    RETURN c + 4
  END IF
  IF c = 43 THEN
    RETURN 62
  END IF
  IF c = 47 THEN
    RETURN 63
  END IF
  IF c = 9 OR c = 10 OR c = 13 OR c = 32 THEN
    RETURN -2
  END IF
  RETURN -1
END FUNC

' The DER a PEM body carries, or [] when it is not plain base64 (a legacy
' "Proc-Type: 4,ENCRYPTED" header, for one, is not).
FUNC __tls_base64(pem AS List OF Byte, from AS Integer, upTo AS Integer) AS List OF Byte
  LET none AS List OF Byte = []
  MUT out AS List OF Byte = []
  MUT acc AS Integer = 0
  MUT held AS Integer = 0
  MUT pad AS Integer = 0
  MUT i AS Integer = from
  WHILE i < upTo
    LET c AS Integer = __tls_at(pem, i)
    IF c = 61 THEN
      pad = pad + 1
    ELSE
      LET v AS Integer = __tls_b64(c)
      IF v = -1 OR (v >= 0 AND pad > 0) THEN
        RETURN none
      END IF
      IF v >= 0 THEN
        acc = (acc * 64 + v) MOD 16777216
        held = held + 6
        IF held >= 8 THEN
          held = held - 8
          out = collections::append(out, __tls_byte(acc / __tls_pow2(held)))
        END IF
      END IF
    END IF
    i = i + 1
  END WHILE
  IF pad > 2 OR len(out) = 0 THEN
    RETURN none
  END IF
  RETURN out
END FUNC

FUNC __tls_pow2(n AS Integer) AS Integer
  MUT p AS Integer = 1
  MUT i AS Integer = 0
  WHILE i < n
    p = p * 2
    i = i + 1
  END WHILE
  RETURN p
END FUNC

' The DER element at `at`: [tag, contentStart, contentLength, end], or [] when its
' header is malformed or it runs past `limit`. Lengths up to three bytes are read.
FUNC __tls_tlv(b AS List OF Byte, at AS Integer, limit AS Integer) AS List OF Integer
  LET none AS List OF Integer = []
  LET tag AS Integer = __tls_at(b, at)
  LET first AS Integer = __tls_at(b, at + 1)
  IF tag < 0 OR first < 0 OR first = 128 OR first > 131 THEN
    RETURN none
  END IF
  MUT size AS Integer = first
  MUT start AS Integer = at + 2
  IF first > 128 THEN
    size = 0
    MUT k AS Integer = 0
    WHILE k < first - 128
      LET d AS Integer = __tls_at(b, start + k)
      IF d < 0 THEN
        RETURN none
      END IF
      size = size * 256 + d
      k = k + 1
    END WHILE
    start = start + first - 128
  END IF
  IF start + size > limit THEN
    RETURN none
  END IF
  RETURN [tag, start, size, start + size]
END FUNC

' A DER element: `tag`, its definite length, then `content`.
FUNC __tls_der(tag AS Integer, content AS List OF Byte) AS List OF Byte
  MUT lengthBytes AS List OF Byte = []
  MUT n AS Integer = len(content)
  IF n < 128 THEN
    lengthBytes = [__tls_byte(n)]
  ELSE
    WHILE n > 0
      lengthBytes = collections::prepend(lengthBytes, __tls_byte(n))
      n = n / 256
    END WHILE
    lengthBytes = collections::prepend(lengthBytes, __tls_byte(128 + len(lengthBytes)))
  END IF
  RETURN collections::append(collections::append([__tls_byte(tag)], lengthBytes), content)
END FUNC

' Element `e` of `b` (a __tls_tlv result) whole, header and content, given where it starts.
FUNC __tls_whole(b AS List OF Byte, at AS Integer, e AS List OF Integer) AS List OF Byte
  RETURN __tls_slice(b, at, __tls_int(e, 3) - at)
END FUNC

' Whether element `e` of `b` is an OID whose content is `oid`.
FUNC __tls_isOid(b AS List OF Byte, e AS List OF Integer, oid AS List OF Integer) AS Boolean
  IF __tls_int(e, 0) <> 6 OR __tls_int(e, 2) <> len(oid) THEN
    RETURN FALSE
  END IF
  RETURN __tls_matches(b, __tls_int(e, 1), __tls_bytes(oid))
END FUNC

FUNC __tls_oidRsa() AS List OF Integer
  RETURN [42, 134, 72, 134, 247, 13, 1, 1, 1]
END FUNC

FUNC __tls_oidEc() AS List OF Integer
  RETURN [42, 134, 72, 206, 61, 2, 1]
END FUNC

' The key as a PKCS#8 PrivateKeyInfo, from the DER of a PEM block of `form`
' (__tls_keyBlock), or [] when that DER is not the structure its label names. PKCS#1
' is wrapped under rsaEncryption; SEC1 under id-ecPublicKey with the curve its [0]
' parameters name (a SEC1 key without them names no curve).
FUNC __tls_toPkcs8(form AS Integer, der AS List OF Byte) AS List OF Byte
  LET none AS List OF Byte = []
  LET outer AS List OF Integer = __tls_tlv(der, 0, len(der))
  IF __tls_int(outer, 0) <> 48 THEN
    RETURN none
  END IF
  LET whole AS List OF Byte = __tls_whole(der, 0, outer)
  IF form = 8 THEN
    RETURN whole
  END IF
  LET version AS List OF Integer = __tls_tlv(der, __tls_int(outer, 1), __tls_int(outer, 3))
  IF __tls_int(version, 0) <> 2 THEN
    RETURN none
  END IF
  MUT alg AS List OF Byte = []
  IF form = 1 THEN
    alg = collections::append(__tls_der(6, __tls_bytes(__tls_oidRsa())), __tls_bytes([5, 0]))
  ELSE
    LET curve AS List OF Byte = __tls_sec1Curve(der, outer)
    IF len(curve) = 0 THEN
      RETURN none
    END IF
    alg = collections::append(__tls_der(6, __tls_bytes(__tls_oidEc())), curve)
  END IF
  LET head AS List OF Byte = collections::append(__tls_bytes([2, 1, 0]), __tls_der(48, alg))
  RETURN __tls_der(48, collections::append(head, __tls_der(4, whole)))
END FUNC

' The [0] parameters' content of the SEC1 ECPrivateKey `outer` in `der` (the curve,
' as a whole DER element), or [] when it has none.
FUNC __tls_sec1Curve(der AS List OF Byte, outer AS List OF Integer) AS List OF Byte
  LET none AS List OF Byte = []
  LET limit AS Integer = __tls_int(outer, 3)
  MUT at AS Integer = __tls_int(outer, 1)
  WHILE at < limit
    LET e AS List OF Integer = __tls_tlv(der, at, limit)
    IF len(e) <> 4 THEN
      RETURN none
    END IF
    IF __tls_int(e, 0) = 160 THEN
      LET inner AS List OF Integer = __tls_tlv(der, __tls_int(e, 1), __tls_int(e, 3))
      IF len(inner) <> 4 THEN
        RETURN none
      END IF
      RETURN __tls_whole(der, __tls_int(e, 1), inner)
    END IF
    at = __tls_int(e, 3)
  END WHILE
  RETURN none
END FUNC

' The top-level elements of a PrivateKeyInfo, flattened: version, algorithm and
' privateKey, four Integers each (a __tls_tlv result), or [] when `p8` is not one.
FUNC __tls_pkcs8Parts(p8 AS List OF Byte) AS List OF Integer
  LET none AS List OF Integer = []
  LET outer AS List OF Integer = __tls_tlv(p8, 0, len(p8))
  LET limit AS Integer = __tls_int(outer, 3)
  LET version AS List OF Integer = __tls_tlv(p8, __tls_int(outer, 1), limit)
  LET alg AS List OF Integer = __tls_tlv(p8, __tls_int(version, 3), limit)
  LET key AS List OF Integer = __tls_tlv(p8, __tls_int(alg, 3), limit)
  IF __tls_int(outer, 0) <> 48 OR __tls_int(version, 0) <> 2 OR __tls_int(alg, 0) <> 48 OR __tls_int(key, 0) <> 4 THEN
    RETURN none
  END IF
  RETURN collections::append(collections::append(version, alg), key)
END FUNC

' The key's kind, decided from its PrivateKeyInfo's algorithm: 1 = RSA (rsaEncryption),
' 2 = EC on P-256 or P-384 (id-ecPublicKey), -1 = any other algorithm or curve
' (Ed25519, Ed448, RSA-PSS, P-521, ...), 0 = not a PrivateKeyInfo at all.
FUNC __tls_keyKind(p8 AS List OF Byte) AS Integer
  LET parts AS List OF Integer = __tls_pkcs8Parts(p8)
  IF len(parts) <> 12 THEN
    RETURN 0
  END IF
  LET algLimit AS Integer = __tls_int(parts, 7)
  LET oid AS List OF Integer = __tls_tlv(p8, __tls_int(parts, 5), algLimit)
  IF len(oid) <> 4 THEN
    RETURN 0
  END IF
  IF __tls_isOid(p8, oid, __tls_oidRsa()) THEN
    RETURN 1
  END IF
  IF NOT __tls_isOid(p8, oid, __tls_oidEc()) THEN
    RETURN -1
  END IF
  LET curve AS List OF Integer = __tls_tlv(p8, __tls_int(oid, 3), algLimit)
  IF __tls_isOid(p8, curve, [42, 134, 72, 206, 61, 3, 1, 7]) OR __tls_isOid(p8, curve, [43, 129, 4, 0, 34]) THEN
    RETURN 2
  END IF
  RETURN -1
END FUNC

' The key in its algorithm's own structure, the form macOS imports and OpenSSL
' decodes by type: PKCS#1 for RSA; for EC, SEC1 carrying the [0] curve parameters
' (Security.framework cannot import a SEC1 key without them, and PKCS#8 keeps the
' curve in the AlgorithmIdentifier instead).
FUNC __tls_toLegacy(kind AS Integer, p8 AS List OF Byte) AS List OF Byte
  LET none AS List OF Byte = []
  LET parts AS List OF Integer = __tls_pkcs8Parts(p8)
  LET inner AS List OF Byte = __tls_slice(p8, __tls_int(parts, 9), __tls_int(parts, 10))
  IF kind = 1 THEN
    RETURN inner
  END IF
  LET outer AS List OF Integer = __tls_tlv(inner, 0, len(inner))
  IF __tls_int(outer, 0) <> 48 THEN
    RETURN none
  END IF
  IF len(__tls_sec1Curve(inner, outer)) > 0 THEN
    RETURN __tls_whole(inner, 0, outer)
  END IF
  ' ECPrivateKey: version, privateKey, then the optional [0] and [1]; [0] goes after
  ' the private key.
  LET limit AS Integer = __tls_int(outer, 3)
  LET version AS List OF Integer = __tls_tlv(inner, __tls_int(outer, 1), limit)
  LET priv AS List OF Integer = __tls_tlv(inner, __tls_int(version, 3), limit)
  IF len(priv) <> 4 THEN
    RETURN none
  END IF
  LET algLimit AS Integer = __tls_int(parts, 7)
  LET oid AS List OF Integer = __tls_tlv(p8, __tls_int(parts, 5), algLimit)
  LET curve AS List OF Integer = __tls_tlv(p8, __tls_int(oid, 3), algLimit)
  LET split AS Integer = __tls_int(priv, 3)
  LET head AS List OF Byte = __tls_slice(inner, __tls_int(outer, 1), split - __tls_int(outer, 1))
  LET params AS List OF Byte = __tls_der(160, __tls_whole(p8, __tls_int(oid, 3), curve))
  LET tail AS List OF Byte = __tls_slice(inner, split, limit - split)
  RETURN __tls_der(48, collections::append(collections::append(head, params), tail))
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper {
        name: "tls_listen",
        gate: HelperGate::WhenUsed(&["listen"]),
        body: Some(BODY),
        import_name: None,
        natively_called_by: &[],
    });
}
