.intel_syntax noprefix
.data
saved_rsp: .quad 0
saved_out: .quad 0
saved_code: .quad 0
.text
.globl _run
_run:
  push rbp
  push rbx
  push r12
  push r13
  push r14
  push r15
  mov [rip+saved_rsp], rsp
  mov [rip+saved_out], rdx
  mov [rip+saved_code], rdi
  mov rsp, rcx
  movdqu xmm0, [rsi+128]
  movdqu xmm1, [rsi+144]
  movdqu xmm2, [rsi+160]
  movdqu xmm3, [rsi+176]
  movdqu xmm4, [rsi+192]
  movdqu xmm5, [rsi+208]
  movdqu xmm6, [rsi+224]
  movdqu xmm7, [rsi+240]
  movdqu xmm8, [rsi+256]
  movdqu xmm9, [rsi+272]
  movdqu xmm10, [rsi+288]
  movdqu xmm11, [rsi+304]
  movdqu xmm12, [rsi+320]
  movdqu xmm13, [rsi+336]
  movdqu xmm14, [rsi+352]
  movdqu xmm15, [rsi+368]
  mov rax, [rsi]
  mov rcx, [rsi+8]
  mov rdx, [rsi+16]
  mov rbx, [rsi+24]
  mov rbp, [rsi+40]
  mov rdi, [rsi+56]
  mov r8, [rsi+64]
  mov r9, [rsi+72]
  mov r10, [rsi+80]
  mov r11, [rsi+88]
  mov r12, [rsi+96]
  mov r13, [rsi+104]
  mov r14, [rsi+112]
  mov r15, [rsi+120]
  mov rsi, [rsi+48]
  call qword ptr [rip+saved_code]
  push rax
  mov rax, [rip+saved_out]
  mov [rax+8], rcx
  mov [rax+16], rdx
  mov [rax+24], rbx
  mov [rax+40], rbp
  mov [rax+48], rsi
  mov [rax+56], rdi
  mov [rax+64], r8
  mov [rax+72], r9
  mov [rax+80], r10
  mov [rax+88], r11
  mov [rax+96], r12
  mov [rax+104], r13
  mov [rax+112], r14
  mov [rax+120], r15
  movdqu [rax+128], xmm0
  movdqu [rax+144], xmm1
  movdqu [rax+160], xmm2
  movdqu [rax+176], xmm3
  movdqu [rax+192], xmm4
  movdqu [rax+208], xmm5
  movdqu [rax+224], xmm6
  movdqu [rax+240], xmm7
  movdqu [rax+256], xmm8
  movdqu [rax+272], xmm9
  movdqu [rax+288], xmm10
  movdqu [rax+304], xmm11
  movdqu [rax+320], xmm12
  movdqu [rax+336], xmm13
  movdqu [rax+352], xmm14
  movdqu [rax+368], xmm15
  pop qword ptr [rax]
  mov [rax+32], rsp
  mov rsp, [rip+saved_rsp]
  pop r15
  pop r14
  pop r13
  pop r12
  pop rbx
  pop rbp
  ret
