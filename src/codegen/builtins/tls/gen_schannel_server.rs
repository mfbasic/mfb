// Included into gen_schannel.rs. The server-path listen helpers: listen (bind/listen + build
// the Schannel server credential from a PEM cert+key) and the PEM/container helpers it uses.
// accept (accept + the AcceptSecurityContext handshake) and closeListener
// (FreeCredentialsHandle + closesocket) are in `gen_schannel_accept.rs`. The accepted socket
// reuses the client's read/write/close helpers over the shared `st::` STATE block; a
// `st::SERVER` marker tells `lower_tls_close` not to free the listener-owned credential
// (plan-47-J / plan-06-tls-server.md).

const SECPKG_CRED_INBOUND: &str = "1";
// CryptStringToBinaryA dwFlags: CRYPT_STRING_BASE64HEADER strips the PEM armor.
const CRYPT_STRING_BASE64HEADER: &str = "0";
// X509_ASN_ENCODING(1) | PKCS_7_ASN_ENCODING(0x10000).
const X509_PKCS7_ENCODING: &str = "65537";

// --- listener persistent state (arena block pointed at by listener record+16) ---
// Persisted across accept() calls: the server credential, the cert context, and
// the CNG key/provider handles (the key deleted and both freed at closeListener).
mod stl {
    pub const SC_CRED: usize = 0; // SCH_CREDENTIALS (72; 96-byte slot)
    pub const CERTPTR: usize = 96; // PCCERT_CONTEXT (paCred points here) (8)
    pub const CRED: usize = 104; // CredHandle (16)
    pub const EXPIRY: usize = 120; // TimeStamp (8)
    pub const CBBIN: usize = 128; // CryptStringToBinaryA cbBinary (u32, reused)
    pub const BYTESRD: usize = 136; // ReadFile lpNumberOfBytesRead (u32, reused)
    // bug-864: the server key is a NAMED CNG key in the user's software key storage
    // provider (Schannel reaches a CNG key only by name: an ephemeral handle, through
    // either association property, yields SEC_E_NO_CREDENTIALS -- measured, see the
    // bug doc). NKEY != 0 means the key exists in the store and must be deleted.
    pub const NPROV: usize = 144; // NCRYPT_PROV_HANDLE
    pub const NKEY: usize = 152; // NCRYPT_KEY_HANDLE
    pub const NBUF: usize = 160; // NCryptBuffer { cbBuffer, BufferType, pvBuffer } (16)
    pub const NDESC: usize = 176; // NCryptBufferDesc { ulVersion, cBuffers, pBuffers } (16)
    pub const KEYNAME: usize = 192; // wide key name "M"+hex(pid)+hex(WORK ptr)+NUL (56)
    pub const KPI: usize = 248; // CRYPT_KEY_PROV_INFO (48)
    pub const TLS_PARAMS: usize = 296; // bug-1146: the credential's TLS_PARAMETERS (40)
    pub const SIZE: usize = 336;
}

/// The key name's UTF-16 byte count with its NUL: 'M', 8 hex digits of the process
/// id, 16 of the WORK block's address, NUL. The name is unique per listener in this
/// process (the WORK address) and across processes (the pid): the store is per USER,
/// so two servers of one user share it, and an address alone could name -- and with
/// `NCRYPT_OVERWRITE_KEY_FLAG`, replace -- another process's live key.
const KEYNAME_BYTES: usize = (1 + 8 + 16 + 1) * 2;

/// The listener's certificate PEM read buffer and its DER buffer, each one arena
/// block of this size (PEM certificates are well under it; DER is smaller than its
/// base64). Both are `lower_tls_listen`'s scratch, freed at `done` (bug-1150).
const PEM_BUFFER_BYTES: usize = 65536;
const _: () = assert!(stl::KEYNAME + KEYNAME_BYTES <= stl::KPI);

// bug-864: NCryptImportKey's key-name parameter (`NCRYPTBUFFER_PKCS_KEY_NAME`) and
// `NCRYPT_OVERWRITE_KEY_FLAG` (ncrypt.h / bcrypt.h).
const NCRYPTBUFFER_PKCS_KEY_NAME: &str = "45";
const NCRYPT_OVERWRITE_KEY_FLAG: &str = "128";

/// The size of the arena WORK block a `tls::Listener`'s
/// `TLS_SCHANNEL_OFFSET_BLOCK` points at, re-exported for the registry's
/// live-slot descriptor (bug-464). Arena-allocated, so a thread transfer copies
/// it rather than aliasing the sender's arena.
pub(crate) const LISTENER_BLOCK_SIZE: usize = stl::SIZE;

/// A Win64 external call that does NOT sign-extend its return — for the pointer-
/// and BOOL-returning CryptoAPI/file calls (a `sign_extend_word` on a 64-bit
/// HANDLE/pointer return would corrupt any value with bit 31 set). Args 0..=3 are
/// caller-set ABI roles; args 4.. are spilled to the Win64 stack tail above the
/// shadow (mirroring `sspi_call`, whose only difference is the trailing extend).
fn win_call(
    from: &str,
    symbol: &str,
    n_args: usize,
    sext: bool,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
) -> Result<(), String> {
    if n_args > 4 {
        let stack = n_args - 4;
        let frame = (0x20 + stack * 8 + 15) & !15;
        ins.push(abi::subtract_stack(frame));
        for i in 0..stack {
            ins.push(abi::store_u64(abi::c_arg(4 + i), abi::stack_pointer(), 0x20 + i * 8));
        }
        platform.emit_external_call(symbol, from, imports, ins, rel)?;
        ins.push(abi::add_stack(frame));
    } else {
        platform.emit_external_call(symbol, from, imports, ins, rel)?;
    }
    if sext {
        ins.push(abi::sign_extend_word(abi::return_register(), abi::return_register()));
    }
    Ok(())
}

/// Read the whole file whose UTF-8 path is the MFB `String` at frame `path_off`
/// into a fresh 64 KiB arena buffer; leave the buffer pointer at `buf_off` and the
/// byte count at `len_off`. `wide_off`/`hfile_off` are caller scratch frame slots;
/// `work_off` holds the arena WORK pointer (its `stl::BYTESRD` receives the
/// ReadFile count). PEM cert/key files are well under 64 KiB.
///
/// bug-1150: the wide path copy and the read buffer are the enclosing helper's
/// scratch (`wide`, `buf`, declared null at its top), released at its `done` on
/// every path; the file handle is closed before any read failure is reported.
#[allow(clippy::too_many_arguments)]
fn emit_read_file(
    symbol: &str,
    tag: &str,
    path_off: usize,
    wide_off: usize,
    hfile_off: usize,
    buf_off: usize,
    len_off: usize,
    work_off: usize,
    fail: &str,
    alloc_fail: &str,
    wide: &HelperScratch,
    buf: &HelperScratch,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
 vregs: &mut Vregs) -> Result<(), String> {
    let v10 = vregs.next();
    let v11 = vregs.next();
    let read_ok = vregs.next();
    // Marshal the path to UTF-16 for CreateFileW.
    emit_wide_cstring(symbol, path_off, wide_off, alloc_fail, imports, platform, ins, rel)?;
    ins.extend([
        abi::load_u64(wide.pointer, abi::stack_pointer(), wide_off),
        abi::move_immediate(wide.size, "Integer", &WIDE_CSTRING_BYTES.to_string()),
    ]);
    // Allocate the 64 KiB read buffer.
    ins.extend([
        abi::move_immediate(abi::return_register(), "Integer", &PEM_BUFFER_BYTES.to_string()),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
    ]);
    emit_alloc(symbol, ins, rel, alloc_fail);
    ins.extend([
        abi::store_u64(abi::mfb_return(1), abi::stack_pointer(), buf_off),
        abi::move_register(buf.pointer, abi::mfb_return(1)),
        abi::move_immediate(buf.size, "Integer", &PEM_BUFFER_BYTES.to_string()),
    ]);
    // CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
    //   FILE_ATTRIBUTE_NORMAL, NULL).
    ins.extend([
        abi::load_u64(abi::return_register(), abi::stack_pointer(), wide_off),
        abi::move_immediate(abi::c_arg(1), "Integer", "2147483648"), // GENERIC_READ 0x80000000
        abi::move_immediate(abi::c_arg(2), "Integer", "1"),          // FILE_SHARE_READ
        abi::move_immediate(abi::c_arg(3), "Integer", "0"),          // lpSecurityAttributes
        abi::move_immediate(abi::c_arg(4), "Integer", "3"),          // OPEN_EXISTING
        abi::move_immediate(abi::c_arg(5), "Integer", "128"),        // FILE_ATTRIBUTE_NORMAL
        abi::move_immediate(abi::c_arg(6), "Integer", "0"),          // hTemplateFile
    ]);
    win_call(symbol, "CreateFileW", 7, false, imports, platform, ins, rel)?;
    // INVALID_HANDLE_VALUE is (HANDLE)-1 (full 64-bit -1) → < 0.
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(fail),
        abi::store_u64(abi::return_register(), abi::stack_pointer(), hfile_off),
    ]);
    // ReadFile(hFile, buf, 65536, &bytesRead, NULL). A regular disk file satisfies
    // one ReadFile up to EOF; PEM cert/key files are tiny.
    ins.extend([
        abi::load_u64(abi::return_register(), abi::stack_pointer(), hfile_off),
        abi::load_u64(abi::c_arg(1), abi::stack_pointer(), buf_off),
        abi::move_immediate(abi::c_arg(2), "Integer", &PEM_BUFFER_BYTES.to_string()),
        abi::load_u64(&v10, abi::stack_pointer(), work_off),
        abi::add_immediate(abi::c_arg(3), &v10, stl::BYTESRD),
        abi::move_immediate(abi::c_arg(4), "Integer", "0"),
    ]);
    // Zero the count slot first (ReadFile writes only the low DWORD).
    ins.push(abi::store_u64(abi::ZERO, &v10, stl::BYTESRD));
    win_call(symbol, "ReadFile", 5, false, imports, platform, ins, rel)?;
    // CloseHandle(hFile) before judging the read, so a failed or empty read does
    // not leak the handle (bug-1150).
    ins.extend([
        abi::move_register(read_ok, abi::return_register()),
        abi::load_u64(abi::return_register(), abi::stack_pointer(), hfile_off),
    ]);
    win_call(symbol, "CloseHandle", 1, false, imports, platform, ins, rel)?;
    let read_done = format!("{symbol}_{tag}_read_done");
    ins.extend([
        abi::compare_immediate(read_ok, "0"),
        abi::branch_eq(fail), // BOOL FALSE
        abi::load_u64(&v10, abi::stack_pointer(), work_off),
        abi::load_u32(&v11, &v10, stl::BYTESRD),
        abi::store_u64(&v11, abi::stack_pointer(), len_off),
        abi::compare_immediate(&v11, "0"),
        abi::branch_ne(&read_done),
        abi::branch(fail), // empty file → not a valid PEM
        abi::label(&read_done),
    ]);
    Ok(())
}

/// PEM(base64-armored) buffer at `pem_off`/`pem_len_off` → DER in a fresh arena
/// buffer, pointer left at `der_off` and byte count at `der_len_off`. `work_off`
/// holds the arena WORK pointer (its `stl::CBBIN` is the in/out size DWORD). The
/// buffer is the enclosing helper's scratch `der`, released at its `done`
/// (bug-1150).
#[allow(clippy::too_many_arguments)]
fn emit_pem_to_der(
    symbol: &str,
    pem_off: usize,
    pem_len_off: usize,
    der_off: usize,
    der_len_off: usize,
    work_off: usize,
    fail: &str,
    alloc_fail: &str,
    der: &HelperScratch,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
 vregs: &mut Vregs) -> Result<(), String> {
    let v10 = vregs.next();
    let v9 = vregs.next();
    let v11 = vregs.next();
    // DER is smaller than its base64 PEM; a buffer the size of the PEM is ample.
    ins.extend([
        abi::move_immediate(abi::return_register(), "Integer", &PEM_BUFFER_BYTES.to_string()),
        abi::move_immediate(abi::c_arg(1), "Integer", "1"),
    ]);
    emit_alloc(symbol, ins, rel, alloc_fail);
    ins.extend([
        abi::store_u64(abi::mfb_return(1), abi::stack_pointer(), der_off),
        abi::move_register(der.pointer, abi::mfb_return(1)),
        abi::move_immediate(der.size, "Integer", &PEM_BUFFER_BYTES.to_string()),
    ]);
    // Seed the in/out capacity DWORD with the buffer size.
    ins.extend([
        abi::load_u64(&v10, abi::stack_pointer(), work_off),
        abi::move_immediate(&v9, "Integer", &PEM_BUFFER_BYTES.to_string()),
        abi::store_u32(&v9, &v10, stl::CBBIN),
        // CryptStringToBinaryA(pem, pemLen, BASE64HEADER, der, &cbBin, NULL, NULL)
        abi::load_u64(abi::return_register(), abi::stack_pointer(), pem_off),
        abi::load_u64(abi::c_arg(1), abi::stack_pointer(), pem_len_off),
        abi::move_immediate(abi::c_arg(2), "Integer", CRYPT_STRING_BASE64HEADER),
        abi::load_u64(abi::c_arg(3), abi::stack_pointer(), der_off),
        abi::add_immediate(abi::c_arg(4), &v10, stl::CBBIN),
        abi::move_immediate(abi::c_arg(5), "Integer", "0"),
        abi::move_immediate(abi::c_arg(6), "Integer", "0"),
    ]);
    win_call(symbol, "CryptStringToBinaryA", 7, false, imports, platform, ins, rel)?;
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(fail), // BOOL FALSE
        abi::load_u64(&v10, abi::stack_pointer(), work_off),
        abi::load_u32(&v11, &v10, stl::CBBIN),
        abi::store_u64(&v11, abi::stack_pointer(), der_len_off),
    ]);
    Ok(())
}

/// Build the listener's unique wide (UTF-16LE) key name at WORK.KEYNAME: 'M', the 8
/// hex digits of the process id at frame `pid_off`, the 16 hex digits of the WORK
/// arena pointer, and a NUL (see [`KEYNAME_BYTES`]). No external calls, so plain
/// vregs are fine.
fn emit_key_name(symbol: &str, work_off: usize, pid_off: usize, ins: &mut Vec<CodeInstruction>, vregs: &mut Vregs) {
    let base = vregs.next();
    let cursor = vregs.next();
    let value = vregs.next();
    ins.extend([
        abi::load_u64(base, abi::stack_pointer(), work_off),
        abi::move_immediate(value, "Integer", "77"), // 'M'
        abi::store_u16(value, base, stl::KEYNAME),
        abi::add_immediate(cursor, base, stl::KEYNAME + 2),
        // The pid is a DWORD: its 8 digits are the top 8 nibbles once shifted up 32.
        abi::load_u64(value, abi::stack_pointer(), pid_off),
        abi::shift_left_immediate(value, value, 32),
    ]);
    emit_hex_digits(symbol, "pid", &value, &cursor, 8, ins, vregs);
    ins.push(abi::move_register(value, base));
    emit_hex_digits(symbol, "work", &value, &cursor, 16, ins, vregs);
    ins.push(abi::store_u16(abi::ZERO, cursor, 0)); // NUL terminator
}

/// Write the top `count` nibbles of `value` as uppercase UTF-16 hex digits at
/// `cursor`, advancing it. Consumes `value`.
fn emit_hex_digits(
    symbol: &str,
    tag: &str,
    value: &crate::codegen::engine::operand::VirtualRegister,
    cursor: &crate::codegen::engine::operand::VirtualRegister,
    count: usize,
    ins: &mut Vec<CodeInstruction>,
    vregs: &mut Vregs,
) {
    let i = vregs.next();
    let nibble = vregs.next();
    let digit = vregs.next();
    let loop_l = format!("{symbol}_kn_{tag}_loop");
    let digit_l = format!("{symbol}_kn_{tag}_digit");
    let emit_l = format!("{symbol}_kn_{tag}_emit");
    let done_l = format!("{symbol}_kn_{tag}_done");
    ins.extend([
        abi::move_immediate(i, "Integer", "0"),
        abi::label(&loop_l),
        abi::compare_immediate(i, &count.to_string()),
        abi::branch_eq(&done_l),
        abi::shift_right_immediate(nibble, value, 60), // top nibble
        abi::compare_immediate(nibble, "10"),
        abi::branch_lt(&digit_l),
        abi::add_immediate(digit, nibble, 55), // 'A' - 10
        abi::branch(&emit_l),
        abi::label(&digit_l),
        abi::add_immediate(digit, nibble, 48), // '0'
        abi::label(&emit_l),
        abi::store_u16(digit, cursor, 0),
        abi::add_immediate(cursor, cursor, 2),
        abi::shift_left_immediate(value, value, 4),
        abi::add_immediate(i, i, 1),
        abi::branch(&loop_l),
        abi::label(&done_l),
    ]);
}

// ---------------------------------------------------------------------------
// tls.listenKey(host, port, certPath, keyKind, pkcs8, legacy, backlog) -> Listener
// (the native half of tls::listen; bug-864)
// ---------------------------------------------------------------------------
pub(crate) fn lower_tls_listen(
    symbol: &str,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
) -> Result<TlsBodyParts, String> {
    let mut vregs = Vregs::new();
    let v9 = vregs.next();
    let v10 = vregs.next();
    let v11 = vregs.next();
    let v18 = vregs.next();
    let v15 = vregs.next();
    const HOST: usize = 8;
    const PORT: usize = 16;
    const CERT: usize = 24;
    // bug-864: `keyKind` (0 = not a readable key) and the PKCS#8 key list
    // `__tls_listen` built -- the blob `NCryptImportKey` reads for RSA and EC alike.
    const KIND: usize = 32;
    const BACKLOG: usize = 40;
    const HINTS: usize = 48; // 48..96
    const RES: usize = 96;
    const FD: usize = 104;
    const HOSTCSTR: usize = 112;
    const ONE: usize = 120;
    const WORK: usize = 128; // arena WORK ptr (stl::*)
    const WIDE: usize = 136; // wide path scratch
    const PEMBUF: usize = 144;
    const PEMLEN: usize = 152;
    const HFILE: usize = 160;
    const DERBUF: usize = 168;
    const DERLEN: usize = 176;
    const P8PTR: usize = 184; // the PKCS#8 list's bytes
    const P8LEN: usize = 192; // and their count
    const SERVICE: usize = 200; // getaddrinfo service: NULL, or &SERVICE_STR
    const SERVICE_STR: usize = 208; // the C string "0" for the bind-all path
    const PKCS8: usize = 216; // the `pkcs8` key `List OF Byte`
    const PID: usize = 224; // GetCurrentProcessId, for the key name
    const FRAME_SIZE: usize = 0x100;
    const _: () = assert!(PID + 8 <= FRAME_SIZE);

    let addr_off = platform.addrinfo_addr_offset();
    let null_host = format!("{symbol}_null_host");
    let resolved = format!("{symbol}_resolved");
    let resolve_fail = format!("{symbol}_resolve_fail");
    let socket_fail = format!("{symbol}_socket_fail");
    let op_fail = format!("{symbol}_op_fail");
    let tls_fail_fd = format!("{symbol}_tls_fail_fd");
    let alloc_fail = format!("{symbol}_alloc_fail");
    let keystore_fail_fd = format!("{symbol}_keystore_fail_fd");
    let done = format!("{symbol}_done");

    let mut ins: Vec<CodeInstruction> = Vec::new();
    let mut rel = Vec::new();
    // bug-575: the host C-string `getaddrinfo` reads is this helper's own scratch.
    // Declared here, ahead of every branch that can reach `done`, because the
    // empty-host bind-all path branches to `null_host` and stores a plain 0 in
    // `HOSTCSTR` without allocating: the release must read a null there.
    let host_scratch = HelperScratch::declare(&mut vregs, &mut ins);
    // bug-1150: the certificate path's wide copy, its PEM read buffer and its DER
    // buffer are scratch too, and so is the WORK block until the listener record
    // owns it: a failed listen returns it (after releasing the certificate context
    // and credential it holds, `emit_listen_fail_work_cleanup`), a successful one
    // hands it to the record and nulls the scratch pointer. Declared here, null,
    // for the same reason as `host_scratch`: every exit reaches `done`, most of
    // them before these blocks exist.
    let wide_scratch = HelperScratch::declare(&mut vregs, &mut ins);
    let pem_scratch = HelperScratch::declare(&mut vregs, &mut ins);
    let der_scratch = HelperScratch::declare(&mut vregs, &mut ins);
    let work_scratch_until_the_listener_owns_it = HelperScratch::declare(&mut vregs, &mut ins);
    ins.extend([
        abi::store_u64(abi::return_register(), abi::stack_pointer(), HOST),
        abi::store_u64(abi::c_arg(1), abi::stack_pointer(), PORT),
        abi::store_u64(abi::c_arg(2), abi::stack_pointer(), CERT),
        abi::store_u64(abi::c_arg(3), abi::stack_pointer(), KIND),
        abi::store_u64(abi::c_arg(4), abi::stack_pointer(), PKCS8),
        abi::store_u64(abi::c_arg(6), abi::stack_pointer(), BACKLOG),
        // bug-864: the failure exits read WORK to delete a stored key; they are
        // reachable before the block exists (its alloc can fail), so it starts NULL.
        abi::store_u64(abi::ZERO, abi::stack_pointer(), WORK),
    ]);
    // bug-876: a port outside 0..=65535 is ErrAddressInvalid (the `resolve_fail`
    // arm), refused before getaddrinfo/socket exactly as tcp::listen does.
    crate::codegen::os::socket::shared::emit_endpoint_check(HOST, PORT, &resolve_fail, &mut ins, &mut vregs);
    // bug-2583: the certificate path is widened after the listening socket is bound
    // (`emit_read_file`, MultiByteToWideChar with cbMultiByte = -1, so it stops at a NUL),
    // so its embedded-NUL refusal is made here, before anything is acquired.
    super::gen_shared::emit_refuse_embedded_nul(symbol, "cert_arg", CERT, &done, &mut ins, &mut rel, &mut vregs);
    // hints: zero 48 bytes, ai_flags=AI_PASSIVE|AF_INET, ai_socktype=SOCK_STREAM.
    for o in (0..48).step_by(8) {
        ins.push(abi::store_u64(abi::ZERO, abi::stack_pointer(), HINTS + o));
    }
    ins.extend([
        abi::move_immediate(&v9, "Integer", super::gen_shared::HINTS_FAMILY_WORD_PASSIVE),
        abi::store_u64(&v9, abi::stack_pointer(), HINTS),
        abi::move_immediate(&v9, "Integer", super::gen_shared::SOCK_STREAM),
        abi::store_u64(&v9, abi::stack_pointer(), HINTS + 8),
        // A named host resolves with a NULL service; only bind-all sets one.
        abi::store_u64(abi::ZERO, abi::stack_pointer(), SERVICE),
        // Empty host => NULL node (bind all interfaces).
        abi::load_u64(&v9, abi::stack_pointer(), HOST),
        abi::load_u64(&v9, &v9, 0),
        abi::compare_immediate(&v9, "0"),
        abi::branch_eq(&null_host),
    ]);
    super::gen_shared::emit_cstring(
        symbol,
        "host",
        HOST,
        HOSTCSTR,
        &alloc_fail,
        &done,
        &host_scratch,
        &mut ins,
        &mut rel,
        &mut vregs,
    );
    ins.extend([
        abi::branch(&resolved),
        abi::label(&null_host),
        abi::store_u64(abi::ZERO, abi::stack_pointer(), HOSTCSTR),
        // bug-597: Winsock's getaddrinfo, like glibc's, refuses a NULL node AND a
        // NULL service, so bind-all points service at the C string "0" (bug-113's
        // shape). The real port overwrites sin_port afterward.
        abi::move_immediate(&v9, "Integer", "48"),
        abi::store_u64(&v9, abi::stack_pointer(), SERVICE_STR),
        abi::add_immediate(&v9, abi::stack_pointer(), SERVICE_STR),
        abi::store_u64(&v9, abi::stack_pointer(), SERVICE),
        abi::label(&resolved),
        // getaddrinfo(host, service, &hints, &res)
        abi::load_u64(abi::return_register(), abi::stack_pointer(), HOSTCSTR),
        abi::load_u64(abi::c_arg(1), abi::stack_pointer(), SERVICE),
        abi::add_immediate(abi::c_arg(2), abi::stack_pointer(), HINTS),
        abi::add_immediate(abi::c_arg(3), abi::stack_pointer(), RES),
    ]);
    platform.emit_external_call("getaddrinfo", symbol, imports, &mut ins, &mut rel)?;
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(&resolve_fail),
        // socket(ai_family, ai_socktype, ai_protocol)
        abi::load_u64(&v9, abi::stack_pointer(), RES),
        abi::load_u32(abi::return_register(), &v9, 4),
        abi::load_u32(abi::c_arg(1), &v9, 8),
        abi::load_u32(abi::c_arg(2), &v9, 12),
    ]);
    platform.emit_external_call("socket", symbol, imports, &mut ins, &mut rel)?;
    ins.extend([
        abi::sign_extend_word(abi::return_register(), abi::return_register()),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(&socket_fail),
        abi::store_u64(abi::return_register(), abi::stack_pointer(), FD),
        // Overwrite sin_port (ai_addr + 2/3) with the requested port.
        abi::load_u64(&v9, abi::stack_pointer(), RES),
        abi::load_u64(&v9, &v9, addr_off),
        abi::load_u64(&v10, abi::stack_pointer(), PORT),
        abi::shift_right_immediate(&v11, &v10, 8),
        abi::store_u8(&v11, &v9, 2),
        abi::store_u8(&v10, &v9, 3),
        // setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, 4) — best effort.
        abi::move_immediate(&v9, "Integer", "1"),
        abi::store_u64(&v9, abi::stack_pointer(), ONE),
        abi::load_u64(abi::return_register(), abi::stack_pointer(), FD),
        abi::move_immediate(abi::c_arg(1), "Integer", platform.sol_socket()),
        abi::move_immediate(abi::c_arg(2), "Integer", platform.so_reuseaddr()),
        abi::add_immediate(abi::c_arg(3), abi::stack_pointer(), ONE),
        abi::move_immediate(abi::c_arg(4), "Integer", "4"),
    ]);
    sspi_call(symbol, "setsockopt", "ws2_32.dll", 5, imports, platform, &mut ins, &mut rel)?;
    ins.extend([
        // bind(fd, ai_addr, ai_addrlen)
        abi::load_u64(abi::return_register(), abi::stack_pointer(), FD),
        abi::load_u64(&v9, abi::stack_pointer(), RES),
        abi::load_u64(abi::c_arg(1), &v9, addr_off),
        abi::load_u32(abi::c_arg(2), &v9, 16),
    ]);
    platform.emit_external_call("bind", symbol, imports, &mut ins, &mut rel)?;
    ins.extend([
        abi::sign_extend_word(abi::return_register(), abi::return_register()),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(&op_fail),
        // listen(fd, backlog)
        abi::load_u64(abi::return_register(), abi::stack_pointer(), FD),
        abi::load_u64(abi::c_arg(1), abi::stack_pointer(), BACKLOG),
    ]);
    platform.emit_external_call("listen", symbol, imports, &mut ins, &mut rel)?;
    ins.extend([
        abi::sign_extend_word(abi::return_register(), abi::return_register()),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_lt(&op_fail),
        // freeaddrinfo(res)
        abi::load_u64(abi::return_register(), abi::stack_pointer(), RES),
    ]);
    platform.emit_external_call("freeaddrinfo", symbol, imports, &mut ins, &mut rel)?;

    // --- Build the Schannel server credential from the PEM cert + key ---
    // Allocate the persistent WORK block (zeroed) that the listener record points at.
    ins.extend([
        abi::move_immediate(abi::return_register(), "Integer", &stl::SIZE.to_string()),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
    ]);
    emit_alloc(symbol, &mut ins, &mut rel, &tls_fail_fd);
    ins.extend([
        abi::store_u64(abi::mfb_return(1), abi::stack_pointer(), WORK),
        abi::move_register(work_scratch_until_the_listener_owns_it.pointer, abi::mfb_return(1)),
        abi::move_immediate(
            work_scratch_until_the_listener_owns_it.size,
            "Integer",
            &stl::SIZE.to_string(),
        ),
    ]);
    ins.push(abi::move_register(&v10, abi::mfb_return(1)));
    for o in (0..stl::SIZE).step_by(8) {
        ins.push(abi::store_u64(abi::ZERO, &v10, o));
    }

    // cert: PEM file -> DER -> CertCreateCertificateContext -> WORK.CERTPTR.
    emit_read_file(symbol, "cert", CERT, WIDE, HFILE, PEMBUF, PEMLEN, WORK, &tls_fail_fd, &tls_fail_fd, &wide_scratch, &pem_scratch, imports, platform, &mut ins, &mut rel, &mut vregs)?;
    emit_pem_to_der(symbol, PEMBUF, PEMLEN, DERBUF, DERLEN, WORK, &tls_fail_fd, &tls_fail_fd, &der_scratch, imports, platform, &mut ins, &mut rel, &mut vregs)?;
    // CertCreateCertificateContext(X509|PKCS7, der, cbDer). The context holds its
    // own copy of the encoding, so the DER buffer is scratch freed at `done`
    // (bug-1150; a `--debug` build fills freed arena memory, and box 206 served the
    // certificate intact after it).
    ins.extend([
        abi::move_immediate(abi::return_register(), "Integer", X509_PKCS7_ENCODING),
        abi::load_u64(abi::c_arg(1), abi::stack_pointer(), DERBUF),
        abi::load_u64(abi::c_arg(2), abi::stack_pointer(), DERLEN),
    ]);
    win_call(symbol, "CertCreateCertificateContext", 3, false, imports, platform, &mut ins, &mut rel)?;
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(&tls_fail_fd),
        abi::load_u64(&v10, abi::stack_pointer(), WORK),
        abi::store_u64(abi::return_register(), &v10, stl::CERTPTR),
    ]);

    // bug-864: the key. `keyKind` 0 is a file `__tls_listen` could not read as a key,
    // which fails here, where importing it would have, exactly as it always did.
    ins.extend([
        abi::load_u64(v9, abi::stack_pointer(), KIND),
        abi::compare_immediate(v9, "0"),
        abi::branch_eq(&tls_fail_fd),
    ]);
    emit_store_server_key(
        symbol,
        WORK,
        PKCS8,
        P8PTR,
        P8LEN,
        PID,
        &tls_fail_fd,
        &keystore_fail_fd,
        imports,
        platform,
        &mut ins,
        &mut rel,
        &mut vregs,
    )?;

    // bug-1146: SCH_CREDENTIALS { cCreds=1; paCred=&WORK.CERTPTR; dwFlags=STRONG_CRYPTO }
    // + TLS_PARAMETERS (below TLS 1.2 disabled), into the zeroed WORK block. TLS 1.3
    // is offered; plan-66-F's TLS 1.2 pin (a CryptoAPI key cannot sign RSA-PSS) has
    // no reason left since bug-864 made the key a CNG key.
    ins.extend([
        abi::load_u64(v18, abi::stack_pointer(), WORK),
        abi::move_immediate(v9, "Integer", SCH_USE_STRONG_CRYPTO),
    ]);
    emit_sch_credentials(&v18, stl::SC_CRED, stl::TLS_PARAMS, Some(stl::CERTPTR), &v9, &mut ins, &mut vregs);
    // AcquireCredentialsHandleW(NULL, USP_NAME, SECPKG_CRED_INBOUND, NULL,
    //   &SCH_CREDENTIALS, NULL, NULL, &WORK.CRED, &WORK.EXPIRY)
    ins.push(abi::move_immediate(abi::return_register(), "Integer", "0"));
    wide_addr(symbol, abi::c_arg(1), USP_NAME, &mut ins, &mut rel);
    ins.extend([
        abi::move_immediate(abi::c_arg(2), "Integer", SECPKG_CRED_INBOUND),
        abi::move_immediate(abi::c_arg(3), "Integer", "0"),
    ]);
    sspi_call_ext(
        symbol,
        "AcquireCredentialsHandleW",
        WORK,
        &[Some(stl::SC_CRED), None, None, Some(stl::CRED), Some(stl::EXPIRY)],
        imports,
        platform,
        &mut ins,
        &mut rel,
     &mut vregs)?;
    ins.extend([
        abi::move_register(&v15, abi::return_register()),
        abi::compare_immediate(&v15, "0"),
        abi::branch_lt(&tls_fail_fd),
    ]);

    // Build the listener record: canonical header { tag, fd, closed=0, STATE=0 }
    // then the tail { WORK block ptr @TLS_SCHANNEL_OFFSET_BLOCK } (plan-80).
    ins.extend([
        abi::move_immediate(abi::return_register(), "Integer", TLS_RECORD_SIZE),
        abi::move_immediate(abi::c_arg(1), "Integer", "8"),
    ]);
    emit_alloc(symbol, &mut ins, &mut rel, &tls_fail_fd);
    ins.extend([
        // The record owns the WORK block from here on; `closeListener` frees it.
        abi::move_immediate(work_scratch_until_the_listener_owns_it.pointer, "Integer", "0"),
        abi::move_immediate(&v9, "Integer", RESOURCE_TAG_TLS_LISTENER),
        abi::store_u64(&v9, abi::mfb_return(1), RESOURCE_OFFSET_TAG),
        // bug-755: a fresh record is unowned until a binding claims it.
        abi::store_u64(abi::ZERO, abi::mfb_return(1), RESOURCE_OFFSET_OWNER),
        abi::store_u64(abi::ZERO, abi::mfb_return(1), TLS_OFFSET_STATE),
        abi::load_u64(&v9, abi::stack_pointer(), FD),
        abi::store_u64(&v9, abi::mfb_return(1), TLS_OFFSET_FD),
        abi::store_u64(abi::ZERO, abi::mfb_return(1), TLS_OFFSET_CLOSED),
        abi::load_u64(&v9, abi::stack_pointer(), WORK),
        abi::store_u64(&v9, abi::mfb_return(1), TLS_SCHANNEL_OFFSET_BLOCK),
        abi::move_register(RESULT_VALUE_REGISTER, abi::mfb_return(1)),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_OK_TAG),
        abi::branch(&done),
    ]);

    // Error paths.
    // Credential-build failure with the listen fd open: delete a key already stored
    // (bug-864: it lives in the user's key store, not in this process, so a failed
    // listen would leave one behind per attempt), close the fd, report ErrTlsFailed.
    ins.push(abi::label(&tls_fail_fd));
    emit_listen_fail_work_cleanup(symbol, "tls", WORK, imports, platform, &mut ins, &mut rel, &mut vregs)?;
    emit_listen_fail_key_cleanup(symbol, "tls", WORK, imports, platform, &mut ins, &mut rel, &mut vregs)?;
    ins.push(abi::load_u64(abi::return_register(), abi::stack_pointer(), FD));
    platform.emit_external_call("closesocket", symbol, imports, &mut ins, &mut rel)?;
    emit_fail(symbol, "ErrTlsFailed", &mut ins, &mut rel, &done);
    // bug-1137: the user's key store could not be opened or written. Schannel serves
    // only a stored key, and the store needs the user's profile loaded; the error
    // says so (`KEYSTORE_MESSAGE`).
    ins.push(abi::label(&keystore_fail_fd));
    emit_listen_fail_work_cleanup(symbol, "ks", WORK, imports, platform, &mut ins, &mut rel, &mut vregs)?;
    emit_listen_fail_key_cleanup(symbol, "ks", WORK, imports, platform, &mut ins, &mut rel, &mut vregs)?;
    ins.push(abi::load_u64(abi::return_register(), abi::stack_pointer(), FD));
    platform.emit_external_call("closesocket", symbol, imports, &mut ins, &mut rel)?;
    emit_fail_keystore(symbol, &mut ins, &mut rel, &done);
    // bind/listen failure: close the fd, ErrNetworkFailed.
    ins.push(abi::label(&op_fail));
    ins.push(abi::load_u64(abi::return_register(), abi::stack_pointer(), FD));
    platform.emit_external_call("closesocket", symbol, imports, &mut ins, &mut rel)?;
    // socket() failure: release the resolver results, ErrNetworkFailed.
    ins.push(abi::label(&socket_fail));
    ins.push(abi::load_u64(abi::return_register(), abi::stack_pointer(), RES));
    platform.emit_external_call("freeaddrinfo", symbol, imports, &mut ins, &mut rel)?;
    emit_fail(symbol, "ErrNetworkFailed", &mut ins, &mut rel, &done);
    ins.push(abi::label(&resolve_fail));
    emit_fail(symbol, "ErrAddressInvalid", &mut ins, &mut rel, &done);
    ins.push(abi::label(&alloc_fail));
    emit_fail(symbol, "ErrOutOfMemory", &mut ins, &mut rel, &done);

    ins.push(abi::label(&done));
    emit_helper_scratch_release(
        symbol,
        &[
            host_scratch,
            wide_scratch,
            pem_scratch,
            der_scratch,
            work_scratch_until_the_listener_owns_it,
        ],
        &mut vregs,
        &mut ins,
        &mut rel,
    );
    ins.push(abi::return_());
    Ok((ins, rel, FRAME_SIZE))
}

/// bug-1137: the message a key-store failure raises `ErrTlsFailed` with, in place of
/// the generic TLS one: a Windows TLS server needs the user's profile loaded.
pub(crate) const KEYSTORE_MESSAGE: &str = "TLS server key could not be stored in the user's \
     key store: a Windows TLS server (tls::listen, http::serverSSL) needs the user's \
     profile loaded, so it must run as a logged-in user.";
/// Its `mfb.string.v1` data object (see `gen_schannel::data_objects`).
pub(crate) const KEYSTORE_MESSAGE_SYMBOL: &str = "_mfb_tls_str_keystore";

/// [`emit_fail`] for `ErrTlsFailed` with [`KEYSTORE_MESSAGE`] as the message.
fn emit_fail_keystore(
    symbol: &str,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    done: &str,
) {
    let (code, _) = crate::codegen::registry::runtime_error_emission("ErrTlsFailed")
        .expect("ErrTlsFailed is an errorCode constant");
    ins.extend([
        abi::move_immediate(RESULT_VALUE_REGISTER, "Integer", code),
        abi::move_immediate(RESULT_TAG_REGISTER, "Integer", RESULT_ERR_TAG),
    ]);
    crate::codegen::memory::data::data_objects::push_error_message_address(
        symbol,
        KEYSTORE_MESSAGE_SYMBOL,
        ins,
        rel,
    );
    ins.push(abi::branch(done));
}

/// bug-864: store the server key -- RSA or EC alike -- in the user's key store and bind
/// it to the certificate. `pkcs8_off` holds the PKCS#8 key list.
///
/// The key is imported as a NAMED, persisted key in the Microsoft Software Key Storage
/// Provider under WORK.KEYNAME, and CERT_KEY_PROV_INFO names that provider and key
/// (`dwProvType` 0 = CNG). That is the only key Schannel serves (measured on box 206:
/// an ephemeral CNG handle and an in-memory PFX key both fail
/// `AcquireCredentialsHandleW` with SEC_E_NO_CREDENTIALS). closeListener deletes it,
/// and so does every failed listen after this point (`emit_listen_fail_key_cleanup`).
///
/// Opening the provider or importing the key failing is the key store refusing (no
/// loaded profile, bug-1137): `keystore_fail`. Anything else is `fail`.
#[allow(clippy::too_many_arguments)]
fn emit_store_server_key(
    symbol: &str,
    work_off: usize,
    pkcs8_off: usize,
    p8_off: usize,
    p8_len_off: usize,
    pid_off: usize,
    fail: &str,
    keystore_fail: &str,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    vregs: &mut Vregs,
) -> Result<(), String> {
    let view = [vregs.next(), vregs.next(), vregs.next(), vregs.next(), vregs.next(), vregs.next()];
    ins.push(abi::load_u64(view[0], abi::stack_pointer(), pkcs8_off));
    push_write_payload_view(
        ins, false, view[0], view[1], view[2], view[3], view[4], view[5], p8_len_off, p8_off, fail,
    );
    win_call(symbol, "GetCurrentProcessId", 0, false, imports, platform, ins, rel)?;
    ins.push(abi::store_u64(abi::return_register(), abi::stack_pointer(), pid_off));
    emit_key_name(symbol, work_off, pid_off, ins, vregs);
    let v9 = vregs.next();
    let v10 = vregs.next();
    // NCryptOpenStorageProvider(&WORK.NPROV, MS_KEY_STORAGE_PROVIDER, 0) == ERROR_SUCCESS
    ins.extend([
        abi::load_u64(v10, abi::stack_pointer(), work_off),
        abi::add_immediate(abi::return_register(), v10, stl::NPROV),
    ]);
    wide_addr(symbol, abi::c_arg(1), MS_KSP_NAME, ins, rel);
    ins.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    win_call(symbol, "NCryptOpenStorageProvider", 3, true, imports, platform, ins, rel)?;
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(keystore_fail),
        // NCryptBuffer { cbBuffer = KEYNAME bytes, BufferType = PKCS_KEY_NAME,
        //   pvBuffer = &WORK.KEYNAME }; NCryptBufferDesc { 0, 1, &NBUF }.
        abi::load_u64(v10, abi::stack_pointer(), work_off),
        abi::move_immediate(v9, "Integer", &KEYNAME_BYTES.to_string()),
        abi::store_u32(v9, v10, stl::NBUF),
        abi::move_immediate(v9, "Integer", NCRYPTBUFFER_PKCS_KEY_NAME),
        abi::store_u32(v9, v10, stl::NBUF + 4),
        abi::add_immediate(v9, v10, stl::KEYNAME),
        abi::store_u64(v9, v10, stl::NBUF + 8),
        abi::store_u32(abi::ZERO, v10, stl::NDESC),
        abi::move_immediate(v9, "Integer", "1"),
        abi::store_u32(v9, v10, stl::NDESC + 4),
        abi::add_immediate(v9, v10, stl::NBUF),
        abi::store_u64(v9, v10, stl::NDESC + 8),
        // NCryptImportKey(hProv, 0, L"PKCS8_PRIVATEKEY", &NDESC, &WORK.NKEY, blob, cb,
        //   NCRYPT_OVERWRITE_KEY_FLAG) == ERROR_SUCCESS. Named, so the import itself
        //   persists and finalizes it.
        abi::load_u64(abi::return_register(), v10, stl::NPROV),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
    ]);
    wide_addr(symbol, abi::c_arg(2), NCRYPT_PKCS8_BLOB, ins, rel);
    ins.extend([
        abi::load_u64(v10, abi::stack_pointer(), work_off),
        abi::add_immediate(abi::c_arg(3), v10, stl::NDESC),
        abi::add_immediate(abi::c_arg(4), v10, stl::NKEY),
        abi::load_u64(abi::c_arg(5), abi::stack_pointer(), p8_off),
        abi::load_u64(abi::c_arg(6), abi::stack_pointer(), p8_len_off),
        abi::move_immediate(abi::c_arg(7), "Integer", NCRYPT_OVERWRITE_KEY_FLAG),
    ]);
    win_call(symbol, "NCryptImportKey", 8, true, imports, platform, ins, rel)?;
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_ne(keystore_fail),
    ]);
    // CRYPT_KEY_PROV_INFO { pwszContainerName=&KEYNAME;
    //   pwszProvName=MS_KEY_STORAGE_PROVIDER; dwProvType=0 (CNG); dwFlags=0;
    //   cProvParam=0; rgProvParam=NULL; dwKeySpec=0 }. The block init zeroed the rest.
    ins.extend([
        abi::load_u64(v10, abi::stack_pointer(), work_off),
        abi::add_immediate(v9, v10, stl::KEYNAME),
        abi::store_u64(v9, v10, stl::KPI),
    ]);
    wide_addr(symbol, v9, MS_KSP_NAME, ins, rel);
    ins.extend([
        abi::load_u64(v10, abi::stack_pointer(), work_off),
        abi::store_u64(v9, v10, stl::KPI + 8),
        // CertSetCertificateContextProperty(cert, CERT_KEY_PROV_INFO_PROP_ID=2, 0, &kpi)
        abi::load_u64(abi::return_register(), v10, stl::CERTPTR),
        abi::move_immediate(abi::c_arg(1), "Integer", "2"),
        abi::move_immediate(abi::c_arg(2), "Integer", "0"),
        abi::add_immediate(abi::c_arg(3), v10, stl::KPI),
    ]);
    win_call(symbol, "CertSetCertificateContextProperty", 4, false, imports, platform, ins, rel)?;
    ins.extend([
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(fail), // BOOL FALSE
    ]);
    Ok(())
}

/// bug-1150: release what a failed `tls::listen` built into its WORK block before the
/// block itself goes back to the arena (it is `work_scratch_until_the_listener_owns_it`,
/// freed at `done`): the credential handle (`FreeCredentialsHandle`, when
/// `AcquireCredentialsHandleW` filled it — only the record's allocation can fail
/// after that) and the certificate context (`CertFreeCertificateContext`). Mirrors
/// closeListener's order, each step guarded on what it needs; a NULL WORK skips
/// everything. `tag` keeps the labels of each emission apart.
#[allow(clippy::too_many_arguments)]
fn emit_listen_fail_work_cleanup(
    symbol: &str,
    tag: &str,
    work_off: usize,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    vregs: &mut Vregs,
) -> Result<(), String> {
    let v9 = vregs.next();
    let v10 = vregs.next();
    let done = format!("{symbol}_{tag}_fw_done");
    let no_cred = format!("{symbol}_{tag}_fw_no_cred");
    ins.extend([
        abi::load_u64(v9, abi::stack_pointer(), work_off),
        abi::compare_immediate(v9, "0"),
        abi::branch_eq(&done),
        // A CredHandle is two pointer-sized words; the zeroed WORK holds 0/0 until
        // AcquireCredentialsHandleW succeeds.
        abi::load_u64(v10, v9, stl::CRED),
        abi::load_u64(v9, v9, stl::CRED + 8),
        abi::or_registers(v10, v10, v9),
        abi::compare_immediate(v10, "0"),
        abi::branch_eq(&no_cred),
        abi::load_u64(v9, abi::stack_pointer(), work_off),
        abi::add_immediate(abi::return_register(), v9, stl::CRED),
    ]);
    sspi_call(symbol, "FreeCredentialsHandle", SECUR32, 1, imports, platform, ins, rel)?;
    ins.extend([
        abi::label(&no_cred),
        abi::load_u64(v9, abi::stack_pointer(), work_off),
        abi::load_u64(abi::return_register(), v9, stl::CERTPTR),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(&done),
    ]);
    win_call(symbol, "CertFreeCertificateContext", 1, false, imports, platform, ins, rel)?;
    ins.push(abi::label(&done));
    Ok(())
}

/// bug-864: undo a stored server key when `tls::listen` fails after storing it (a later
/// CertSetCertificateContextProperty or AcquireCredentialsHandleW failure). Mirrors
/// closeListener's teardown, each step guarded on the handle it needs:
/// `NCryptDeleteKey` (which also frees the handle) when the import succeeded, then
/// `NCryptFreeObject` on the provider when it was opened. WORK itself is NULL until it
/// is allocated, which skips everything. `tag` keeps the labels of each emission apart.
#[allow(clippy::too_many_arguments)]
fn emit_listen_fail_key_cleanup(
    symbol: &str,
    tag: &str,
    work_off: usize,
    imports: &HashMap<String, String>,
    platform: &dyn CodegenPlatform,
    ins: &mut Vec<CodeInstruction>,
    rel: &mut Vec<CodeRelocation>,
    vregs: &mut Vregs,
) -> Result<(), String> {
    let v9 = vregs.next();
    let done = format!("{symbol}_{tag}_fk_done");
    let no_nkey = format!("{symbol}_{tag}_fk_no_nkey");
    ins.extend([
        abi::load_u64(v9, abi::stack_pointer(), work_off),
        abi::compare_immediate(v9, "0"),
        abi::branch_eq(&done),
        abi::load_u64(abi::return_register(), v9, stl::NKEY),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(&no_nkey),
        abi::move_immediate(abi::c_arg(1), "Integer", "0"),
    ]);
    win_call(symbol, "NCryptDeleteKey", 2, true, imports, platform, ins, rel)?;
    ins.extend([
        abi::label(&no_nkey),
        abi::load_u64(v9, abi::stack_pointer(), work_off),
        abi::load_u64(abi::return_register(), v9, stl::NPROV),
        abi::compare_immediate(abi::return_register(), "0"),
        abi::branch_eq(&done),
    ]);
    win_call(symbol, "NCryptFreeObject", 1, true, imports, platform, ins, rel)?;
    ins.push(abi::label(&done));
    Ok(())
}
