/* plan-171-I: execute every x86-64 pool-register expansion under Rosetta 2 and
 * check it against the instruction's meaning. Reads the case list
 * `encode::tests::pool_registers` writes (`op k=v,... slot|- hex` per line);
 * see README.md. Exit 0 iff every case on every trial is right. */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

extern void run(void *code, uint64_t *in, uint64_t *out, void *stack_top);
static const char *G[16] = {"rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi",
                            "r8",  "r9",  "r10", "r11", "r12", "r13", "r14", "r15"};
static uint64_t rng = 88172645463325252ULL;
static uint64_t rnd(void) { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; return rng; }
static int gi(const char *n) { for (int i = 0; i < 16; i++) if (!strcmp(G[i], n)) return i; return -1; }
static uint8_t stackbuf[65536] __attribute__((aligned(16)));
static uint8_t mem[512] __attribute__((aligned(16)));

struct field { char name[16]; char value[16]; };
static struct field F[8]; static int nf;
static const char *get(const char *name) { for (int i = 0; i < nf; i++) if (!strcmp(F[i].name, name)) return F[i].value; return NULL; }
static int reg_of(const char *name) { const char *v = get(name); return v ? gi(v) : -1; }

static uint64_t rbit(uint64_t x) { uint64_t r = 0; for (int i = 0; i < 64; i++) if (x >> i & 1) r |= 1ULL << (63 - i); return r; }

int main(int argc, char **argv) {
  FILE *f = fopen(argv[1], "r");
  if (!f) { perror(argv[1]); return 2; }
  static char line[8192];
  uint8_t *code = mmap(0, 65536, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANON, -1, 0);
  if (code == MAP_FAILED) { perror("mmap"); return 2; }
  long cases = 0, bad = 0;
  while (fgets(line, sizeof line, f)) {
    char op[32], fields[512], slot[16], hex[4096];
    if (sscanf(line, "%31s %511s %15s %4095s", op, fields, slot, hex) != 4) continue;
    nf = 0;
    for (char *tok = strtok(fields, ","); tok; tok = strtok(NULL, ",")) {
      char *eq = strchr(tok, '=');
      *eq = 0; snprintf(F[nf].name, 16, "%s", tok); snprintf(F[nf].value, 16, "%s", eq + 1); nf++;
    }
    size_t n = strlen(hex) / 2;
    for (size_t i = 0; i < n; i++) { unsigned v; sscanf(hex + 2 * i, "%2x", &v); code[i] = (uint8_t)v; }
    code[n] = 0xC3;
    int dst = reg_of("dst"), lhs = reg_of("lhs"), rhs = reg_of("rhs"), src = reg_of("src");
    int base = reg_of("base"), out_reg = reg_of(get("carry_out") ? "carry_out" : "borrow_out");
    int cin = reg_of(get("carry_in") ? "carry_in" : "borrow_in"), minuend = reg_of("minuend");
    for (int trial = 0; trial < 6; trial++) {
      uint64_t in[48], out[48];
      for (int i = 0; i < 48; i++) in[i] = rnd();
      if (trial == 1) for (int i = 0; i < 16; i++) in[i] &= 0xff;
      if (cin >= 0) in[cin] &= 1;
      if (!strcmp(op, "udiv") || !strcmp(op, "sdiv")) {
        if (in[rhs] == 0) in[rhs] = 7;
        if (trial == 2) in[rhs] = rnd() % 1000 + 1;
        if (!strcmp(op, "sdiv") && in[lhs] == 0x8000000000000000ULL && in[rhs] == ~0ULL) in[rhs] = 3;
      }
      double xv = 0;
      if (!strcmp(op, "fcvtas_x_from_d")) {
        xv = ((double)(int64_t)(rnd() % 2000001) - 1000000.0) / 2.0;
        if (trial == 3) xv = 0.49999999999999994;
        if (trial == 4) xv = -2.5;
        memcpy(&in[16 + 2 * 1], &xv, 8);
      }
      long offset = get("offset") ? atol(get("offset")) : 0;
      for (int i = 0; i < 512; i++) mem[i] = (uint8_t)rnd();
      uint8_t before[512]; memcpy(before, mem, 512);
      if (base >= 0) in[base] = (uint64_t)(mem + 128) - (uint64_t)offset;
      /* plan-171-J: an indexed access reads [base + idx*scale]. */
      int idx = reg_of("idx");
      uint64_t width = strstr(op, "u64") ? 8 : strstr(op, "u32") ? 4 : strstr(op, "u16") ? 2 : 1;
      if (idx >= 0) {
        uint64_t scale = get("scaled") && !strcmp(get("scaled"), "1") ? width : 1;
        in[idx] = rnd() % 5;
        in[base] = (uint64_t)(mem + 128) - in[idx] * scale;
      }
      memset(stackbuf, 0x5A, sizeof stackbuf);
      run(code, in, out, stackbuf + 32768);
      uint64_t a = lhs >= 0 ? in[lhs] : 0, b = rhs >= 0 ? in[rhs] : 0, want = 0, want_out = 0;
      uint64_t c = cin >= 0 ? in[cin] : 0;
      int has_dst = 1, has_out = 0, killed[16] = {0};
      if (!strcmp(op, "lslv")) want = a << (b & 63);
      else if (!strcmp(op, "lsrv")) want = a >> (b & 63);
      else if (!strcmp(op, "asrv")) want = (uint64_t)((int64_t)a >> (b & 63));
      else if (!strcmp(op, "rorv")) { unsigned s = b & 63; want = s ? (a >> s | a << (64 - s)) : a; }
      else if (!strcmp(op, "rorv_w")) { uint32_t v = (uint32_t)a; unsigned s = b & 31; want = s ? (uint32_t)(v >> s | v << (32 - s)) : v; }
      else if (!strcmp(op, "umulh")) want = (uint64_t)(((unsigned __int128)a * b) >> 64);
      else if (!strcmp(op, "smulh")) want = (uint64_t)(((__int128)(int64_t)a * (int64_t)b) >> 64);
      else if (!strcmp(op, "udiv")) { want = a / b; killed[0] = killed[2] = 1; }
      else if (!strcmp(op, "sdiv")) { want = (uint64_t)((int64_t)a / (int64_t)b); killed[0] = killed[2] = 1; }
      else if (!strcmp(op, "add")) want = a + b;
      else if (!strcmp(op, "sub")) want = a - b;
      else if (!strcmp(op, "and")) want = a & b;
      else if (!strcmp(op, "orr")) want = a | b;
      else if (!strcmp(op, "eor")) want = a ^ b;
      else if (!strcmp(op, "mul")) want = a * b;
      else if (!strcmp(op, "rbit")) want = rbit(in[src]);
      else if (!strcmp(op, "fcvtas_x_from_d")) want = (uint64_t)llround(xv);
      else if (!strcmp(op, "msub")) { want = in[minuend] - a * b; killed[0] = 1; }
      else if (!strcmp(op, "add_carry")) {
        unsigned __int128 s = (unsigned __int128)a + b + c; want = (uint64_t)s; want_out = (uint64_t)(s >> 64); has_out = 1;
      } else if (!strcmp(op, "sub_borrow")) {
        want = a - b - c; want_out = ((unsigned __int128)b + c > a); has_out = 1;
      } else if (!strcmp(op, "ldr_u64")) memcpy(&want, before + 128, 8);
      else if (!strcmp(op, "ldr_u8")) want = before[128];
      else if (!strcmp(op, "str_u64") || !strcmp(op, "str_u8")) {
        has_dst = 0;
        uint64_t v = in[src];
        if (!strcmp(op, "str_u64")) memcpy(before + 128, &v, 8); else before[128] = (uint8_t)v;
      } else if (!strcmp(op, "add_shift")) want = a + (b << atoi(get("shift")));
      else if (strstr(op, "_mem")) {
        uint64_t v; memcpy(&v, before + 128, 8);
        if (!strcmp(op, "add_mem")) want = a + v;
        else if (!strcmp(op, "sub_mem")) want = a - v;
        else if (!strcmp(op, "and_mem")) want = a & v;
        else if (!strcmp(op, "orr_mem")) want = a | v;
        else if (!strcmp(op, "eor_mem")) want = a ^ v;
        else want = a * v;
      } else if (idx >= 0 && !strncmp(op, "ldr", 3)) {
        memcpy(&want, before + 128, width);
        if (width < 8) want &= (1ULL << (8 * width)) - 1;
      } else if (idx >= 0) {
        has_dst = 0;
        uint64_t v = in[src];
        memcpy(before + 128, &v, width);
      } else { printf("unknown op %s\n", op); return 2; }
      int wrong = 0;
      if (has_dst && out[dst] != want) wrong = 1;
      if (has_out && out_reg >= 0 && out[out_reg] != want_out) wrong = 1;
      for (int r = 0; r < 16; r++) {
        if (r == 4 || (has_dst && r == dst) || (has_out && r == out_reg) || killed[r]) continue;
        if (out[r] != in[r]) wrong = 1;
      }
      for (int x = 16; x < 16 + 30; x++) if (out[x] != in[x]) wrong = 1; /* xmm0-xmm14 */
      if (memcmp(before, mem, 512)) wrong = 1;
      cases++;
      if (wrong) {
        bad++;
        if (bad < 20) {
          printf("WRONG %s %s slot=%s trial %d\n", op, line, slot, trial);
          for (int r = 0; r < 16; r++) if (out[r] != in[r]) printf("  %s: %llx -> %llx\n", G[r], (unsigned long long)in[r], (unsigned long long)out[r]);
          printf("  want %llx\n", (unsigned long long)want);
        }
      }
    }
  }
  printf("%ld runs, %ld wrong\n", cases, bad);
  return bad != 0;
}
