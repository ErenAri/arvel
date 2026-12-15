# =============================================================================
# ARVEL Stage 2 Compiler: arvel-min (Written in pure `arvel-asm` assembly)
# Assembled purely by Stage 1 `arvel-asm` (built by Stage 0 `hex0_gen2`).
# Zero external compilers, linkers, assemblers, or libc.
#
# Compiles valid ARVEL-Min source (stdin) -> `arvel-asm` assembly (stdout).
# Output pipes directly into `arvel-asm` -> standalone Linux x86-64 ELF64.
#
# Register conventions inside arvel-min:
#   r15 = base pointer to `g_state` (global compiler state in BSS)
#   r14 = output write cursor inside OUT_BUF
#   All helper functions preserve r14, r15 (and callee-saved rbx, r12, r13).
# =============================================================================

# Offsets from r15 (g_state):
#   +0x00: src_ptr   (current scan ptr in SRC_BUF)
#   +0x08: src_end   (end of input in SRC_BUF)
#   +0x10: tok_kind  (current token kind)
#   +0x18: tok_val   (integer value if tok_kind == TK_INT)
#   +0x20: tok_len   (length of tok_str)
#   +0x28: lbl_id    (monotonically increasing label counter)
#   +0x30: loc_cnt   (current function local+param count)
#   +0x38: loc_slots (number of stack local slots allocated in current fn)
#   +0x40: loop_sp   (nested loop stack depth)
#   +0x48: fld_cnt   (total struct fields registered)
#   +0x50: out_base  (start of OUT_BUF)
#   +0x58: tok_str_p (ptr to 64-byte tok_str buffer)
#   +0x60: loc_tab_p (ptr to LOCALS_TAB: 256 x 32B)
#   +0x68: fld_tab_p (ptr to FIELDS_TAB: 256 x 32B)
#   +0x70: lp_stk_p  (ptr to LOOP_STK: 64 x 16B)
#   +0x78: struct_sz (current struct size temp)
#   +0x80: fn_has_ret (1 if last stmt was explicit return)
#   +0x88: arg_cnt   (temp arg count)

# Token kinds:
#   0  = EOF
#   1  = IDENT
#   2  = INT
#   10 = '('    11 = ')'    12 = '{'    13 = '}'
#   14 = ','    15 = ';'    16 = ':'    17 = '.'
#   18 = '['    19 = ']'
#   20 = '+'    21 = '-'    22 = '*'    23 = '/'    24 = '%'
#   25 = '+%'   26 = '-%'   27 = '*%'
#   28 = '&'    29 = '|'    30 = '^'    31 = '!'    32 = '~'
#   33 = '<<'   34 = '>>'
#   35 = '=='   36 = '!='   37 = '<'    38 = '<='   39 = '>'    40 = '>='
#   41 = '&&'   42 = '||'
#   43 = '='    44 = '+='   45 = '-='   46 = '->'   47 = '::'

# =============================================================================
# _start: initialize BSS pointers, read stdin, emit prologue, compile, flush
# =============================================================================
:_start
lea r15, bss_start
# Layout in BSS (4 MB available):
#   bss+0x00000: g_state (256B)
#   bss+0x00100: tok_str (64B)
#   bss+0x00200: loc_tab (8192B = 256 x 32B)
#   bss+0x02200: fld_tab (8192B = 256 x 32B)
#   bss+0x04200: lp_stk  (1024B = 64 x 16B)
#   bss+0x05000: SRC_BUF (256 KB)
#   bss+0x45000: OUT_BUF (1 MB)

mov rax, r15
addi rax, 0x00100
st64 [r15+0x58], rax
mov rax, r15
addi rax, 0x00200
st64 [r15+0x60], rax
mov rax, r15
addi rax, 0x02200
st64 [r15+0x68], rax
mov rax, r15
addi rax, 0x04200
st64 [r15+0x70], rax
mov r14, r15
addi r14, 0x45000
st64 [r15+0x50], r14

# Read all stdin into SRC_BUF (r15 + 0x5000)
mov r12, r15
addi r12, 0x05000
st64 [r15+0x00], r12
movi r13, 0
:rd_loop
movi rax, 0
movi rdi, 0
mov rsi, r12
movi rdx, 65536
syscall
cmpi rax, 0
jle rd_done
add r12, rax
add r13, rax
jmp rd_loop
:rd_done
st64 [r15+0x08], r12

# Emit runtime prologue (_start wrapper + traps + syscalls)
lea rsi, s_rt_prologue
call out_str

# Prime lexer with first token
call next_tok

# Top-level compilation loop
:top_loop
ld64 rax, [r15+0x10]
cmpi rax, 0
je top_done

# Check top-level keywords: api, impl, import, pub, priv, fn, struct, const
ld64 rsi, [r15+0x58]
lea rdi, kw_api
call streq
cmpi rax, 1
je skip_to_semi

ld64 rsi, [r15+0x58]
lea rdi, kw_impl
call streq
cmpi rax, 1
je skip_to_semi

ld64 rsi, [r15+0x58]
lea rdi, kw_import
call streq
cmpi rax, 1
je skip_to_semi

ld64 rsi, [r15+0x58]
lea rdi, kw_pub
call streq
cmpi rax, 1
je top_adv

ld64 rsi, [r15+0x58]
lea rdi, kw_priv
call streq
cmpi rax, 1
je top_adv

ld64 rsi, [r15+0x58]
lea rdi, kw_struct
call streq
cmpi rax, 1
je do_struct_decl

ld64 rsi, [r15+0x58]
lea rdi, kw_fn
call streq
cmpi rax, 1
je do_fn_decl

# Unknown top-level token -> skip safely
:top_adv
call next_tok
jmp top_loop

:skip_to_semi
call next_tok
ld64 rax, [r15+0x10]
cmpi rax, 0
je top_done
cmpi rax, 15
jne skip_to_semi
call next_tok
jmp top_loop

:do_struct_decl
call parse_struct_decl
jmp top_loop

:do_fn_decl
call parse_fn_decl
jmp top_loop

:top_done
# Emit BSS label at end of generated assembly
lea rsi, s_bss_footer
call out_str

# Flush OUT_BUF[out_base .. r14] to stdout
ld64 r12, [r15+0x50]
mov r13, r14
sub r13, r12
:wr_loop
cmpi r13, 0
jle comp_ok
movi rax, 1
movi rdi, 1
mov rsi, r12
mov rdx, r13
syscall
cmpi rax, 0
jle comp_err
add r12, rax
sub r13, rax
jmp wr_loop

:comp_ok
movi rax, 60
movi rdi, 0
syscall

:comp_err
movi rax, 60
movi rdi, 1
syscall

# =============================================================================
# Output Buffer Helpers (write to [r14], advance r14)
# =============================================================================
:out_ch
st8 [r14+0], rax
addi r14, 1
ret

:out_str
:os_loop
ld8 rax, [rsi+0]
cmpi rax, 0
je os_done
st8 [r14+0], rax
addi r14, 1
addi rsi, 1
jmp os_loop
:os_done
ret

# out_int(rax = signed 64-bit integer)
:out_int
push rbx
push r12
push r13
cmpi rax, 0
jge oi_pos
# Handle INT64_MIN specially (0x8000000000000000)
movi rbx, -9223372036854775808
cmp rax, rbx
jne oi_neg_norm
lea rsi, s_i64_min
call out_str
jmp oi_ret
:oi_neg_norm
push rax
movi rax, 45
call out_ch
pop rax
neg rax
:oi_pos
cmpi rax, 0
jne oi_nonzero
movi rax, 48
call out_ch
jmp oi_ret
:oi_nonzero
movi r12, 0
movi rbx, 10
:oi_div
cmpi rax, 0
je oi_emit
cqo
idiv rbx
addi rdx, 48
push rdx
addi r12, 1
jmp oi_div
:oi_emit
cmpi r12, 0
je oi_ret
pop rax
call out_ch
subi r12, 1
jmp oi_emit
:oi_ret
pop r13
pop r12
pop rbx
ret

# out_rbp_off(rax = signed offset): prints "+N" if >=0 else "-N"
:out_rbp_off
cmpi rax, 0
jl oro_neg
push rax
movi rax, 43
call out_ch
pop rax
:oro_neg
call out_int
ret

# fresh_lbl() -> rax = unique label number
:fresh_lbl
ld64 rax, [r15+0x28]
addi rax, 1
st64 [r15+0x28], rax
ret

# out_lbl_ref(rax = id): emits "L<id>"
:out_lbl_ref
push rax
movi rax, 76
call out_ch
pop rax
call out_int
ret

# out_lbl_def(rax = id): emits ":L<id>\n"
:out_lbl_def
push rax
movi rax, 58
call out_ch
pop rax
call out_lbl_ref
movi rax, 10
call out_ch
ret

# streq(rsi, rdi) -> rax (1 or 0)
:streq
:sq_l
ld8 rax, [rsi+0]
ld8 rcx, [rdi+0]
cmp rax, rcx
jne sq_n
cmpi rax, 0
je sq_y
addi rsi, 1
addi rdi, 1
jmp sq_l
:sq_y
movi rax, 1
ret
:sq_n
movi rax, 0
ret

# strcpy_24(rdi = dst, rsi = src): copies NUL-terminated string up to 23 bytes
:strcpy_24
push rcx
movi rcx, 0
:sc24_z
mov rax, rdi
add rax, rcx
movi rdx, 0
st8 [rax+0], rdx
addi rcx, 1
cmpi rcx, 24
jb sc24_z
movi rcx, 0
:sc24_c
cmpi rcx, 23
jae sc24_d
ld8 rax, [rsi+0]
cmpi rax, 0
je sc24_d
mov rdx, rdi
add rdx, rcx
st8 [rdx+0], rax
addi rsi, 1
addi rcx, 1
jmp sc24_c
:sc24_d
pop rcx
ret

# =============================================================================
# Lexer: next_tok() populates [r15+0x10]=kind, [r15+0x18]=val, [r15+0x58]=str
# =============================================================================
:next_tok
push rbx
push r12
push r13
ld64 rsi, [r15+0x00]
ld64 rdi, [r15+0x08]

# Skip whitespace & // or /* */ comments
:lx_ws
cmp rsi, rdi
jae lx_eof
ld8 rax, [rsi+0]
cmpi rax, 32
jbe lx_ws_adv
# Check '//' comment
cmpi rax, 47
jne lx_start
mov rbx, rsi
addi rbx, 1
cmp rbx, rdi
jae lx_start
ld8 rcx, [rbx+0]
cmpi rcx, 47
jne lx_start
# Line comment until '\n'
:lx_cmt
addi rsi, 1
cmp rsi, rdi
jae lx_eof
ld8 rax, [rsi+0]
cmpi rax, 10
jne lx_cmt
:lx_ws_adv
addi rsi, 1
jmp lx_ws

:lx_eof
st64 [r15+0x00], rsi
movi rax, 0
st64 [r15+0x10], rax
ld64 rbx, [r15+0x58]
st8 [rbx+0], rax
jmp lx_ret

:lx_start
# Identifier: [A-Za-z_]
cmpi rax, 95
je lx_ident
cmpi rax, 65
jb lx_chk_num
cmpi rax, 90
jbe lx_ident
cmpi rax, 97
jb lx_chk_num
cmpi rax, 122
jbe lx_ident
jmp lx_chk_num

:lx_ident
ld64 r12, [r15+0x58]
movi r13, 0
:lx_id_l
cmp rsi, rdi
jae lx_id_done
ld8 rax, [rsi+0]
# allow A-Z, a-z, 0-9, _
cmpi rax, 95
je lx_id_ok
cmpi rax, 48
jb lx_id_done
cmpi rax, 57
jbe lx_id_ok
cmpi rax, 65
jb lx_id_done
cmpi rax, 90
jbe lx_id_ok
cmpi rax, 97
jb lx_id_done
cmpi rax, 122
ja lx_id_done
:lx_id_ok
cmpi r13, 58
jae lx_id_skip
mov rbx, r12
add rbx, r13
st8 [rbx+0], rax
addi r13, 1
:lx_id_skip
addi rsi, 1
jmp lx_id_l
:lx_id_done
mov rbx, r12
add rbx, r13
movi rax, 0
st8 [rbx+0], rax
st64 [r15+0x00], rsi
movi rax, 1
st64 [r15+0x10], rax
st64 [r15+0x20], r13
jmp lx_ret

:lx_chk_num
cmpi rax, 48
jb lx_punct
cmpi rax, 57
ja lx_punct

# Integer literal: decimal or 0xHEX (allow '_' separators)
movi r12, 0
cmpi rax, 48
jne lx_dec
mov rbx, rsi
addi rbx, 1
cmp rbx, rdi
jae lx_dec
ld8 rcx, [rbx+0]
cmpi rcx, 120
je lx_hex
cmpi rcx, 88
jne lx_dec
:lx_hex
addi rsi, 2
:lx_hex_l
cmp rsi, rdi
jae lx_num_done
ld8 rax, [rsi+0]
cmpi rax, 95
je lx_hex_skip
cmpi rax, 48
jb lx_num_done
cmpi rax, 57
jbe lx_h09
cmpi rax, 65
jb lx_num_done
cmpi rax, 70
jbe lx_hAF
cmpi rax, 97
jb lx_num_done
cmpi rax, 102
ja lx_num_done
subi rax, 87
jmp lx_hacc
:lx_h09
subi rax, 48
jmp lx_hacc
:lx_hAF
subi rax, 55
:lx_hacc
shli r12, 4
or r12, rax
:lx_hex_skip
addi rsi, 1
jmp lx_hex_l

:lx_dec
cmp rsi, rdi
jae lx_num_done
ld8 rax, [rsi+0]
cmpi rax, 95
je lx_dec_skip
cmpi rax, 48
jb lx_num_done
cmpi rax, 57
ja lx_num_done
subi rax, 48
movi rbx, 10
imul r12, rbx
add r12, rax
:lx_dec_skip
addi rsi, 1
jmp lx_dec

:lx_num_done
st64 [r15+0x00], rsi
movi rax, 2
st64 [r15+0x10], rax
st64 [r15+0x18], r12
jmp lx_ret

# Punctuation & Operators
:lx_punct
# Peek next char into rcx (0 if EOF)
movi rcx, 0
mov rbx, rsi
addi rbx, 1
cmp rbx, rdi
jae lx_p_go
ld8 rcx, [rbx+0]
:lx_p_go
# Clear tok_str[0] so keyword checks fail on punct
ld64 r12, [r15+0x58]
movi r13, 0
st8 [r12+0], r13

# Single-char delimiters
cmpi rax, 40
jne lp_1
movi r12, 10
jmp lp_adv1
:lp_1
cmpi rax, 41
jne lp_2
movi r12, 11
jmp lp_adv1
:lp_2
cmpi rax, 123
jne lp_3
movi r12, 12
jmp lp_adv1
:lp_3
cmpi rax, 125
jne lp_4
movi r12, 13
jmp lp_adv1
:lp_4
cmpi rax, 44
jne lp_5
movi r12, 14
jmp lp_adv1
:lp_5
cmpi rax, 59
jne lp_6
movi r12, 15
jmp lp_adv1
:lp_6
cmpi rax, 46
jne lp_7
movi r12, 17
jmp lp_adv1
:lp_7
cmpi rax, 91
jne lp_8
movi r12, 18
jmp lp_adv1
:lp_8
cmpi rax, 93
jne lp_9
movi r12, 19
jmp lp_adv1
:lp_9
cmpi rax, 126
jne lp_10
movi r12, 32
jmp lp_adv1
:lp_10
cmpi rax, 94
jne lp_11
movi r12, 30
jmp lp_adv1
:lp_11
cmpi rax, 47
jne lp_12
movi r12, 23
jmp lp_adv1
:lp_12
cmpi rax, 37
jne lp_13
movi r12, 24
jmp lp_adv1

# ':' or '::'
:lp_13
cmpi rax, 58
jne lp_14
cmpi rcx, 58
jne lp_col1
movi r12, 47
jmp lp_adv2
:lp_col1
movi r12, 16
jmp lp_adv1

# '+' or '+%' or '+='
:lp_14
cmpi rax, 43
jne lp_15
cmpi rcx, 37
jne lp_p2
movi r12, 25
jmp lp_adv2
:lp_p2
cmpi rcx, 61
jne lp_p1
movi r12, 44
jmp lp_adv2
:lp_p1
movi r12, 20
jmp lp_adv1

# '-' or '-%' or '-=' or '->'
:lp_15
cmpi rax, 45
jne lp_16
cmpi rcx, 37
jne lp_m2
movi r12, 26
jmp lp_adv2
:lp_m2
cmpi rcx, 61
jne lp_m3
movi r12, 45
jmp lp_adv2
:lp_m3
cmpi rcx, 62
jne lp_m1
movi r12, 46
jmp lp_adv2
:lp_m1
movi r12, 21
jmp lp_adv1

# '*' or '*%'
:lp_16
cmpi rax, 42
jne lp_17
cmpi rcx, 37
jne lp_mul1
movi r12, 27
jmp lp_adv2
:lp_mul1
movi r12, 22
jmp lp_adv1

# '&' or '&&'
:lp_17
cmpi rax, 38
jne lp_18
cmpi rcx, 38
jne lp_and1
movi r12, 41
jmp lp_adv2
:lp_and1
movi r12, 28
jmp lp_adv1

# '|' or '||'
:lp_18
cmpi rax, 124
jne lp_19
cmpi rcx, 124
jne lp_or1
movi r12, 42
jmp lp_adv2
:lp_or1
movi r12, 29
jmp lp_adv1

# '!' or '!='
:lp_19
cmpi rax, 33
jne lp_20
cmpi rcx, 61
jne lp_not1
movi r12, 36
jmp lp_adv2
:lp_not1
movi r12, 31
jmp lp_adv1

# '=' or '=='
:lp_20
cmpi rax, 61
jne lp_21
cmpi rcx, 61
jne lp_eq1
movi r12, 35
jmp lp_adv2
:lp_eq1
movi r12, 43
jmp lp_adv1

# '<' or '<=' or '<<'
:lp_21
cmpi rax, 60
jne lp_22
cmpi rcx, 61
jne lp_lt2
movi r12, 38
jmp lp_adv2
:lp_lt2
cmpi rcx, 60
jne lp_lt1
movi r12, 33
jmp lp_adv2
:lp_lt1
movi r12, 37
jmp lp_adv1

# '>' or '>=' or '>>'
:lp_22
cmpi rax, 62
jne lp_unk
cmpi rcx, 61
jne lp_gt2
movi r12, 40
jmp lp_adv2
:lp_gt2
cmpi rcx, 62
jne lp_gt1
movi r12, 34
jmp lp_adv2
:lp_gt1
movi r12, 39
jmp lp_adv1

:lp_unk
# Skip unknown char (e.g. '@' attributes)
addi rsi, 1
jmp lx_ws

:lp_adv2
addi rsi, 2
jmp lp_done
:lp_adv1
addi rsi, 1
:lp_done
st64 [r15+0x00], rsi
st64 [r15+0x10], r12
:lx_ret
pop r13
pop r12
pop rbx
ret

# =============================================================================
# Local Symbol Table & Struct Field Table Helpers
# =============================================================================
# loc_add(rsi = name_ptr, rdx = signed rbp_offset)
:loc_add
push r12
push r13
ld64 r12, [r15+0x30]
mov r13, r12
shli r13, 5
ld64 rax, [r15+0x60]
add r13, rax
push rdx
mov rdi, r13
call strcpy_24
pop rdx
st64 [r13+24], rdx
addi r12, 1
st64 [r15+0x30], r12
pop r13
pop r12
ret

# loc_find(rsi = name_ptr) -> rax = rbp_offset, rdx = 1 if found else 0
# Searches backwards so inner bindings shadow outer ones!
:loc_find
push r12
push r13
push r14
mov r14, rsi
ld64 r12, [r15+0x30]
subi r12, 1
:lf_loop
cmpi r12, 0
jl lf_none
mov r13, r12
shli r13, 5
ld64 rax, [r15+0x60]
add r13, rax
mov rsi, r14
mov rdi, r13
call streq
cmpi rax, 1
je lf_found
subi r12, 1
jmp lf_loop
:lf_found
ld64 rax, [r13+24]
movi rdx, 1
jmp lf_ret
:lf_none
movi rax, 0
movi rdx, 0
:lf_ret
pop r14
pop r13
pop r12
ret

# fld_add(rsi = name_ptr, rdx = byte_offset)
:fld_add
push r12
push r13
ld64 r12, [r15+0x48]
mov r13, r12
shli r13, 5
ld64 rax, [r15+0x68]
add r13, rax
push rdx
mov rdi, r13
call strcpy_24
pop rdx
st64 [r13+24], rdx
addi r12, 1
st64 [r15+0x48], r12
pop r13
pop r12
ret

# fld_find(rsi = name_ptr) -> rax = byte_offset, rdx = 1 if found else 0
:fld_find
push r12
push r13
push r14
mov r14, rsi
ld64 r12, [r15+0x48]
subi r12, 1
:ff_loop
cmpi r12, 0
jl ff_none
mov r13, r12
shli r13, 5
ld64 rax, [r15+0x68]
add r13, rax
mov rsi, r14
mov rdi, r13
call streq
cmpi rax, 1
je ff_found
subi r12, 1
jmp ff_loop
:ff_found
ld64 rax, [r13+24]
movi rdx, 1
jmp ff_ret
:ff_none
movi rax, 0
movi rdx, 0
:ff_ret
pop r14
pop r13
pop r12
ret

# skip_type(): consumes a type annotation like `i64`, `u8`, `bool`, `Foo`, `Arena[T]`
:skip_type
call next_tok
ld64 rax, [r15+0x10]
cmpi rax, 18
jne st_done
# skip balanced [...]
movi rcx, 1
:st_br
call next_tok
ld64 rax, [r15+0x10]
cmpi rax, 0
je st_done
cmpi rax, 18
jne st_br2
addi rcx, 1
jmp st_br
:st_br2
cmpi rax, 19
jne st_br
subi rcx, 1
cmpi rcx, 0
jg st_br
call next_tok
:st_done
ret

# =============================================================================
# Struct Declaration: struct Name { pub f1: i64, pub f2: i64 }
# =============================================================================
:parse_struct_decl
push r12
call next_tok                # consume 'struct' -> now at Name
call next_tok                # consume Name -> expect '{'
ld64 rax, [r15+0x10]
cmpi rax, 12
jne psd_done
call next_tok                # consume '{'
movi r12, 0                  # field byte offset = 0
:psd_loop
ld64 rax, [r15+0x10]
cmpi rax, 0
je psd_done
cmpi rax, 13                 # '}'
je psd_end
# Optional 'pub'
ld64 rsi, [r15+0x58]
lea rdi, kw_pub
call streq
cmpi rax, 1
jne psd_fname
call next_tok
:psd_fname
# Register field name -> offset r12
ld64 rsi, [r15+0x58]
mov rdx, r12
call fld_add
addi r12, 8
call next_tok                # consume field name
ld64 rax, [r15+0x10]
cmpi rax, 16                 # ':'
jne psd_comma
call next_tok
call skip_type
:psd_comma
ld64 rax, [r15+0x10]
cmpi rax, 14                 # ','
jne psd_loop
call next_tok
jmp psd_loop
:psd_end
call next_tok                # consume '}'
:psd_done
pop r12
ret

# =============================================================================
# Function Declaration: fn name(let a: i64, ...) -> i64 { body }
# =============================================================================
:parse_fn_decl
push rbx
push r12
push r13
call next_tok                # consume 'fn' -> now at fn name

# Copy fn name to stack (32 bytes)
subi rsp, 32
mov rdi, rsp
ld64 rsi, [r15+0x58]
call strcpy_24
call next_tok                # consume fn name -> expect '('

# Reset per-function locals
movi rax, 0
st64 [r15+0x30], rax
st64 [r15+0x38], rax
st64 [r15+0x40], rax

# Parse parameter list into temporary stack buffer (up to 16 params x 24B = 384B)
subi rsp, 384
movi r12, 0                  # param count
ld64 rax, [r15+0x10]
cmpi rax, 10                 # '('
jne pfn_after_params
call next_tok                # consume '('
:pfn_ploop
ld64 rax, [r15+0x10]
cmpi rax, 11                 # ')'
je pfn_pend
cmpi rax, 0
je pfn_pend
# Optional convention keyword: let / inout / sink
ld64 rsi, [r15+0x58]
lea rdi, kw_let
call streq
cmpi rax, 1
je pfn_skip_conv
ld64 rsi, [r15+0x58]
lea rdi, kw_inout
call streq
cmpi rax, 1
je pfn_skip_conv
ld64 rsi, [r15+0x58]
lea rdi, kw_sink
call streq
cmpi rax, 1
jne pfn_pname
:pfn_skip_conv
call next_tok
:pfn_pname
# Store param name into rsp + r12*24
mov rdi, r12
movi rbx, 24
imul rdi, rbx
add rdi, rsp
ld64 rsi, [r15+0x58]
call strcpy_24
addi r12, 1
call next_tok                # consume param name
ld64 rax, [r15+0x10]
cmpi rax, 16                 # ':'
jne pfn_pcomma
call next_tok
call skip_type
:pfn_pcomma
ld64 rax, [r15+0x10]
cmpi rax, 14                 # ','
jne pfn_ploop
call next_tok
jmp pfn_ploop
:pfn_pend
call next_tok                # consume ')'
:pfn_after_params

# Optional return type '-> Type'
ld64 rax, [r15+0x10]
cmpi rax, 46                 # '->'
jne pfn_chk_body
call next_tok
call skip_type

:pfn_chk_body
# If ';' (declaration only, e.g. in .api), skip!
ld64 rax, [r15+0x10]
cmpi rax, 15
jne pfn_emit_body
call next_tok
addi rsp, 416
jmp pfn_ret

:pfn_emit_body
# Register params into LOCALS_TAB: param i is at [rbp + 16 + (nparams - 1 - i) * 8]
movi r13, 0
:pfn_reg_p
cmp r13, r12
jge pfn_reg_done
mov rsi, r13
movi rbx, 24
imul rsi, rbx
add rsi, rsp
mov rdx, r12
subi rdx, 1
sub rdx, r13
shli rdx, 3
addi rdx, 16
call loc_add
addi r13, 1
jmp pfn_reg_p
:pfn_reg_done

# Emit function label `:fn_<name>\n` + prologue
lea rsi, s_fn_lbl_pfx
call out_str
mov rsi, rsp
addi rsi, 384
call out_str
movi rax, 10
call out_ch
lea rsi, s_fn_prolog
call out_str

# Compile block `{ ... }` (last expr remains in rax!)
call parse_block

# Emit epilogue (leave + ret)
lea rsi, s_fn_epilog
call out_str

addi rsp, 416
:pfn_ret
pop r13
pop r12
pop rbx
ret

# =============================================================================
# Block & Statement Compiler
# =============================================================================
# parse_block: expects '{', compiles statements until '}', leaves last expr in rax
:parse_block
push r12
ld64 rax, [r15+0x10]
cmpi rax, 12                 # '{'
jne pb_ret
call next_tok                # consume '{'
ld64 r12, [r15+0x30]         # save loc_cnt for lexical scoping
:pb_loop
ld64 rax, [r15+0x10]
cmpi rax, 0
je pb_end
cmpi rax, 13                 # '}'
je pb_end
call parse_stmt
jmp pb_loop
:pb_end
st64 [r15+0x30], r12         # restore loc_cnt
ld64 rax, [r15+0x10]
cmpi rax, 13
jne pb_ret
call next_tok                # consume '}'
:pb_ret
pop r12
ret

:parse_stmt
# Check keywords: let, var, if, while, loop, break, continue, return
ld64 rax, [r15+0x10]
cmpi rax, 1                  # IDENT?
jne ps_expr_stmt

ld64 rsi, [r15+0x58]
lea rdi, kw_let
call streq
cmpi rax, 1
je ps_let_var

ld64 rsi, [r15+0x58]
lea rdi, kw_var
call streq
cmpi rax, 1
je ps_let_var

ld64 rsi, [r15+0x58]
lea rdi, kw_if
call streq
cmpi rax, 1
je ps_if

ld64 rsi, [r15+0x58]
lea rdi, kw_while
call streq
cmpi rax, 1
je ps_while

ld64 rsi, [r15+0x58]
lea rdi, kw_loop
call streq
cmpi rax, 1
je ps_loop

ld64 rsi, [r15+0x58]
lea rdi, kw_break
call streq
cmpi rax, 1
je ps_break

ld64 rsi, [r15+0x58]
lea rdi, kw_continue
call streq
cmpi rax, 1
je ps_continue

ld64 rsi, [r15+0x58]
lea rdi, kw_return
call streq
cmpi rax, 1
je ps_return

:ps_expr_stmt
call parse_expr
ld64 rax, [r15+0x10]
cmpi rax, 15
jne ps_ret
call next_tok
:ps_ret
ret

# let / var x [: Type] = expr ;
:ps_let_var
push r12
call next_tok                # consume let/var -> at var name
subi rsp, 32
mov rdi, rsp
ld64 rsi, [r15+0x58]
call strcpy_24
call next_tok                # consume name
ld64 rax, [r15+0x10]
cmpi rax, 16                 # ':'
jne plv_eq
call next_tok
call skip_type
:plv_eq
ld64 rax, [r15+0x10]
cmpi rax, 43                 # '='
jne plv_done
call next_tok
call parse_expr              # RHS value in rax
# Allocate stack slot: loc_slots += 1; offset = -(loc_slots * 8)
ld64 r12, [r15+0x38]
addi r12, 1
st64 [r15+0x38], r12
mov rdx, r12
shli rdx, 3
neg rdx
mov rsi, rsp
call loc_add
# Emit: st64 [rbp<off>], rax
lea rsi, s_st_rbp
call out_str
mov rax, r12
shli rax, 3
neg rax
call out_int
lea rsi, s_st_rax_nl
call out_str
:plv_done
addi rsp, 32
ld64 rax, [r15+0x10]
cmpi rax, 15
jne plv_ret
call next_tok
:plv_ret
pop r12
ret

# return [expr] ;
:ps_return
call next_tok
ld64 rax, [r15+0x10]
cmpi rax, 15
je pr_emit
cmpi rax, 13
je pr_emit
call parse_expr
:pr_emit
lea rsi, s_fn_epilog
call out_str
ld64 rax, [r15+0x10]
cmpi rax, 15
jne pr_ret
call next_tok
:pr_ret
ret

# if cond { then } [else (if ... | { else })]
:ps_if
push r12
push r13
call next_tok                # consume 'if'
call parse_expr              # cond in rax
call fresh_lbl
mov r12, rax                 # L_else
call fresh_lbl
mov r13, rax                 # L_end
lea rsi, s_cmp_zero_je
call out_str
mov rax, r12
call out_lbl_ref
movi rax, 10
call out_ch
call parse_block
# Check 'else'
ld64 rax, [r15+0x10]
cmpi rax, 1
jne pif_no_else
ld64 rsi, [r15+0x58]
lea rdi, kw_else
call streq
cmpi rax, 1
jne pif_no_else
# Has else: jmp L_end; :L_else
lea rsi, s_jmp
call out_str
mov rax, r13
call out_lbl_ref
movi rax, 10
call out_ch
mov rax, r12
call out_lbl_def
call next_tok                # consume 'else'
# Check 'else if'
ld64 rax, [r15+0x10]
cmpi rax, 1
jne pif_else_blk
ld64 rsi, [r15+0x58]
lea rdi, kw_if
call streq
cmpi rax, 1
jne pif_else_blk
call ps_if
jmp pif_end
:pif_else_blk
call parse_block
:pif_end
mov rax, r13
call out_lbl_def
jmp pif_ret
:pif_no_else
mov rax, r12
call out_lbl_def
:pif_ret
pop r13
pop r12
ret

# while cond { body }
:ps_while
push r12
push r13
call next_tok                # consume 'while'
call fresh_lbl
mov r12, rax                 # L_start
call fresh_lbl
mov r13, rax                 # L_end
# Push (L_start, L_end) onto loop stack
ld64 rax, [r15+0x40]
shli rax, 4
ld64 rbx, [r15+0x70]
add rbx, rax
st64 [rbx+0], r12
st64 [rbx+8], r13
ld64 rax, [r15+0x40]
addi rax, 1
st64 [r15+0x40], rax

mov rax, r12
call out_lbl_def
call parse_expr
lea rsi, s_cmp_zero_je
call out_str
mov rax, r13
call out_lbl_ref
movi rax, 10
call out_ch
call parse_block
lea rsi, s_jmp
call out_str
mov rax, r12
call out_lbl_ref
movi rax, 10
call out_ch
mov rax, r13
call out_lbl_def

# Pop loop stack
ld64 rax, [r15+0x40]
subi rax, 1
st64 [r15+0x40], rax
pop r13
pop r12
ret

# loop { body }
:ps_loop
push r12
push r13
call next_tok
call fresh_lbl
mov r12, rax
call fresh_lbl
mov r13, rax
ld64 rax, [r15+0x40]
shli rax, 4
ld64 rbx, [r15+0x70]
add rbx, rax
st64 [rbx+0], r12
st64 [rbx+8], r13
ld64 rax, [r15+0x40]
addi rax, 1
st64 [r15+0x40], rax

mov rax, r12
call out_lbl_def
call parse_block
lea rsi, s_jmp
call out_str
mov rax, r12
call out_lbl_ref
movi rax, 10
call out_ch
mov rax, r13
call out_lbl_def

ld64 rax, [r15+0x40]
subi rax, 1
st64 [r15+0x40], rax
pop r13
pop r12
ret

:ps_break
call next_tok
ld64 rax, [r15+0x40]
subi rax, 1
shli rax, 4
ld64 rbx, [r15+0x70]
add rbx, rax
ld64 rdx, [rbx+8]            # L_end
lea rsi, s_jmp
call out_str
mov rax, rdx
call out_lbl_ref
movi rax, 10
call out_ch
ld64 rax, [r15+0x10]
cmpi rax, 15
jne pbrk_r
call next_tok
:pbrk_r
ret

:ps_continue
call next_tok
ld64 rax, [r15+0x40]
subi rax, 1
shli rax, 4
ld64 rbx, [r15+0x70]
add rbx, rax
ld64 rdx, [rbx+0]            # L_start
lea rsi, s_jmp
call out_str
mov rax, rdx
call out_lbl_ref
movi rax, 10
call out_ch
ld64 rax, [r15+0x10]
cmpi rax, 15
jne pcnt_r
call next_tok
:pcnt_r
ret

# =============================================================================
# Expression Parser (Full Precedence Climbing -> Result in rax)
# =============================================================================
# Precedence (lowest to highest):
#   parse_expr -> assignment (=, +=, -=) on ident or ident.field, else parse_or
#   parse_or   -> ||
#   parse_and  -> &&
#   parse_bor  -> |
#   parse_bxor -> ^
#   parse_band -> &
#   parse_eq   -> ==, !=
#   parse_rel  -> <, <=, >, >=
#   parse_shf  -> <<, >>
#   parse_add  -> +, -, +%, -%
#   parse_mul  -> *, *%, /, %
#   parse_un   -> -, !, ~
#   parse_post -> primary, calls, .field
# =============================================================================

:parse_expr
# Special case: `if` expression!
ld64 rax, [r15+0x10]
cmpi rax, 1
jne pe_not_if
ld64 rsi, [r15+0x58]
lea rdi, kw_if
call streq
cmpi rax, 1
jne pe_not_if
call ps_if
ret
:pe_not_if
# Save lexer position before parsing LHS so we can detect `ident =` or `ident.field =`
push r12
push r13
ld64 rax, [r15+0x10]
cmpi rax, 1
jne pe_fall
# Check if ident is a local variable followed by '=', '+=', '-=', or '.field ='
ld64 rsi, [r15+0x58]
call loc_find
cmpi rdx, 1
jne pe_fall
mov r12, rax                 # r12 = rbp_offset of local

# Save lexer state (src_ptr, tok_kind, tok_str) in case it's NOT an assignment
ld64 r13, [r15+0x00]         # saved src_ptr right after ident
subi rsp, 32
mov rdi, rsp
ld64 rsi, [r15+0x58]
call strcpy_24

call next_tok
ld64 rax, [r15+0x10]
cmpi rax, 43                 # '='
je pe_assign_eq
cmpi rax, 44                 # '+='
je pe_assign_peq
cmpi rax, 45                 # '-='
je pe_assign_meq
cmpi rax, 17                 # '.' -> check `.field =`
je pe_chk_field_assign

# Not an assignment! Restore lexer to ident and parse_or
:pe_restore
st64 [r15+0x00], r13
movi rax, 1
st64 [r15+0x10], rax
ld64 rdi, [r15+0x58]
mov rsi, rsp
call strcpy_24
addi rsp, 32
jmp pe_fall

:pe_chk_field_assign
call next_tok                # consume '.' -> at field name
subi rsp, 32
mov rdi, rsp
ld64 rsi, [r15+0x58]
call strcpy_24
call next_tok                # consume field name -> check '='
ld64 rax, [r15+0x10]
cmpi rax, 43                 # '='
je pe_do_field_assign
# Not field assign! Restore full lexer state
addi rsp, 32
jmp pe_restore

:pe_do_field_assign
mov rsi, rsp
call fld_find                # rax = field byte offset
addi rsp, 32
addi rsp, 32
push rax                     # save field byte offset
call next_tok                # consume '='
call parse_expr              # RHS in rax
lea rsi, s_push_rax
call out_str
# Load base ptr from local [rbp+r12] into rbx
lea rsi, s_ld_rbx_rbp
call out_str
mov rax, r12
call out_rbp_off
lea rsi, s_rbr_nl
call out_str
lea rsi, s_pop_rax
call out_str
pop rdx                      # field offset
lea rsi, s_st_rbx
call out_str
mov rax, rdx
call out_int
lea rsi, s_st_rax_nl
call out_str
jmp pe_ret

:pe_assign_eq
addi rsp, 32
call next_tok
call parse_expr
lea rsi, s_st_rbp
call out_str
mov rax, r12
call out_rbp_off
lea rsi, s_st_rax_nl
call out_str
jmp pe_ret

:pe_assign_peq
addi rsp, 32
call next_tok
call parse_expr
lea rsi, s_mov_rbx_rax
call out_str
lea rsi, s_ld_rax_rbp
call out_str
mov rax, r12
call out_rbp_off
lea rsi, s_rbr_nl
call out_str
lea rsi, s_add_trap
call out_str
lea rsi, s_st_rbp
call out_str
mov rax, r12
call out_rbp_off
lea rsi, s_st_rax_nl
call out_str
jmp pe_ret

:pe_assign_meq
addi rsp, 32
call next_tok
call parse_expr
lea rsi, s_mov_rbx_rax
call out_str
lea rsi, s_ld_rax_rbp
call out_str
mov rax, r12
call out_rbp_off
lea rsi, s_rbr_nl
call out_str
lea rsi, s_sub_trap
call out_str
lea rsi, s_st_rbp
call out_str
mov rax, r12
call out_rbp_off
lea rsi, s_st_rax_nl
call out_str
jmp pe_ret

:pe_fall
call parse_or
:pe_ret
pop r13
pop r12
ret

# || (short-circuit)
:parse_or
push r12
call parse_and
:por_l
ld64 rax, [r15+0x10]
cmpi rax, 42
jne por_r
call next_tok
call fresh_lbl
mov r12, rax
lea rsi, s_or_sc_1
call out_str
mov rax, r12
call out_lbl_ref
movi rax, 10
call out_ch
call parse_and
lea rsi, s_norm_bool
call out_str
mov rax, r12
call out_lbl_def
jmp por_l
:por_r
pop r12
ret

# && (short-circuit)
:parse_and
push r12
call parse_bor
:pand_l
ld64 rax, [r15+0x10]
cmpi rax, 41
jne pand_r
call next_tok
call fresh_lbl
mov r12, rax
lea rsi, s_and_sc_1
call out_str
mov rax, r12
call out_lbl_ref
movi rax, 10
call out_ch
call parse_bor
lea rsi, s_norm_bool
call out_str
mov rax, r12
call out_lbl_def
jmp pand_l
:pand_r
pop r12
ret

# |
:parse_bor
call parse_bxor
:pbor_l
ld64 rax, [r15+0x10]
cmpi rax, 29
jne pbor_r
call next_tok
lea rsi, s_push_rax
call out_str
call parse_bxor
lea rsi, s_bin_or
call out_str
jmp pbor_l
:pbor_r
ret

# ^
:parse_bxor
call parse_band
:pbx_l
ld64 rax, [r15+0x10]
cmpi rax, 30
jne pbx_r
call next_tok
lea rsi, s_push_rax
call out_str
call parse_band
lea rsi, s_bin_xor
call out_str
jmp pbx_l
:pbx_r
ret

# &
:parse_band
call parse_eq
:pba_l
ld64 rax, [r15+0x10]
cmpi rax, 28
jne pba_r
call next_tok
lea rsi, s_push_rax
call out_str
call parse_eq
lea rsi, s_bin_and
call out_str
jmp pba_l
:pba_r
ret

# ==, !=
:parse_eq
push r12
call parse_rel
:peq_l
ld64 r12, [r15+0x10]
cmpi r12, 35
je peq_go
cmpi r12, 36
jne peq_r
:peq_go
call next_tok
lea rsi, s_push_rax
call out_str
call parse_rel
cmpi r12, 35
jne peq_ne
lea rsi, s_bin_eq
call out_str
jmp peq_l
:peq_ne
lea rsi, s_bin_ne
call out_str
jmp peq_l
:peq_r
pop r12
ret

# <, <=, >, >=
:parse_rel
push r12
call parse_shf
:prel_l
ld64 r12, [r15+0x10]
cmpi r12, 37
jb prel_r
cmpi r12, 40
ja prel_r
call next_tok
lea rsi, s_push_rax
call out_str
call parse_shf
cmpi r12, 37
jne pr_le
lea rsi, s_bin_lt
call out_str
jmp prel_l
:pr_le
cmpi r12, 38
jne pr_gt
lea rsi, s_bin_le
call out_str
jmp prel_l
:pr_gt
cmpi r12, 39
jne pr_ge
lea rsi, s_bin_gt
call out_str
jmp prel_l
:pr_ge
lea rsi, s_bin_ge
call out_str
jmp prel_l
:prel_r
pop r12
ret

# <<, >>
:parse_shf
push r12
call parse_add
:pshf_l
ld64 r12, [r15+0x10]
cmpi r12, 33
je pshf_go
cmpi r12, 34
jne pshf_r
:pshf_go
call next_tok
lea rsi, s_push_rax
call out_str
call parse_add
cmpi r12, 33
jne pshf_shr
lea rsi, s_bin_shl
call out_str
jmp pshf_l
:pshf_shr
lea rsi, s_bin_sar
call out_str
jmp pshf_l
:pshf_r
pop r12
ret

# +, -, +%, -%
:parse_add
push r12
call parse_mul
:padd_l
ld64 r12, [r15+0x10]
cmpi r12, 20
je padd_go
cmpi r12, 21
je padd_go
cmpi r12, 25
je padd_go
cmpi r12, 26
je padd_go
jmp padd_r
:padd_go
call next_tok
lea rsi, s_push_rax
call out_str
call parse_mul
cmpi r12, 20
jne pa_sub
lea rsi, s_bin_add_trap
call out_str
jmp padd_l
:pa_sub
cmpi r12, 21
jne pa_addw
lea rsi, s_bin_sub_trap
call out_str
jmp padd_l
:pa_addw
cmpi r12, 25
jne pa_subw
lea rsi, s_bin_add_wrap
call out_str
jmp padd_l
:pa_subw
lea rsi, s_bin_sub_wrap
call out_str
jmp padd_l
:padd_r
pop r12
ret

# *, *%, /, %
:parse_mul
push r12
call parse_un
:pmul_l
ld64 r12, [r15+0x10]
cmpi r12, 22
je pmul_go
cmpi r12, 23
je pmul_go
cmpi r12, 24
je pmul_go
cmpi r12, 27
je pmul_go
jmp pmul_r
:pmul_go
call next_tok
lea rsi, s_push_rax
call out_str
call parse_un
cmpi r12, 22
jne pm_mulw
lea rsi, s_bin_mul_trap
call out_str
jmp pmul_l
:pm_mulw
cmpi r12, 27
jne pm_div
lea rsi, s_bin_mul_wrap
call out_str
jmp pmul_l
:pm_div
cmpi r12, 23
jne pm_rem
lea rsi, s_bin_div_trap
call out_str
jmp pmul_l
:pm_rem
lea rsi, s_bin_rem_trap
call out_str
jmp pmul_l
:pmul_r
pop r12
ret

# Unary: -, !, ~
:parse_un
ld64 rax, [r15+0x10]
cmpi rax, 21                 # '-'
jne pun_not
call next_tok
call parse_un
lea rsi, s_un_neg_trap
call out_str
ret
:pun_not
cmpi rax, 31                 # '!'
jne pun_bnot
call next_tok
call parse_un
lea rsi, s_un_not
call out_str
ret
:pun_bnot
cmpi rax, 32                 # '~'
jne pun_post
call next_tok
call parse_un
lea rsi, s_un_bnot
call out_str
ret
:pun_post
call parse_post
ret

# Postfix: primary followed by optional `.field` chains
:parse_post
call parse_primary
:ppost_l
ld64 rax, [r15+0x10]
cmpi rax, 17                 # '.'
jne ppost_r
call next_tok                # consume '.' -> at field name
ld64 rsi, [r15+0x58]
call fld_find                # rax = byte offset
push rax
call next_tok
pop rdx
lea rsi, s_ld_field
call out_str
mov rax, rdx
call out_int
lea rsi, s_rbr_nl
call out_str
jmp ppost_l
:ppost_r
ret

# Primary: INT, true, false, (expr), ident, call(...), Struct { f: e, ... }
:parse_primary
ld64 rax, [r15+0x10]
cmpi rax, 2                  # INT
jne pp_paren
lea rsi, s_movi_rax
call out_str
ld64 rax, [r15+0x18]
call out_int
movi rax, 10
call out_ch
call next_tok
ret

:pp_paren
cmpi rax, 10                 # '('
jne pp_ident
call next_tok
call parse_expr
ld64 rax, [r15+0x10]
cmpi rax, 11
jne pp_pr
call next_tok
:pp_pr
ret

:pp_ident
cmpi rax, 1                  # IDENT
jne pp_zero

# Check 'true' / 'false'
ld64 rsi, [r15+0x58]
lea rdi, kw_true
call streq
cmpi rax, 1
jne pp_chk_false
lea rsi, s_movi_rax_1
call out_str
call next_tok
ret

:pp_chk_false
ld64 rsi, [r15+0x58]
lea rdi, kw_false
call streq
cmpi rax, 1
jne pp_sym
lea rsi, s_movi_rax_0
call out_str
call next_tok
ret

:pp_sym
# Copy ident name onto stack (32B)
subi rsp, 32
mov rdi, rsp
ld64 rsi, [r15+0x58]
call strcpy_24
call next_tok

# Check '(' -> function call!
ld64 rax, [r15+0x10]
cmpi rax, 10
je pp_call

# Check '{' -> struct literal `TypeName { ... }` ONLY if starts with Uppercase 'A'..'Z' (65..90)!
cmpi rax, 12
jne pp_local_var
ld8 rcx, [rsp+0]
cmpi rcx, 65
jb pp_local_var
cmpi rcx, 90
jbe pp_struct_lit

:pp_local_var
# Otherwise local variable read!
mov rsi, rsp
call loc_find
addi rsp, 32
push rax
lea rsi, s_ld_rax_rbp
call out_str
pop rax
call out_rbp_off
lea rsi, s_rbr_nl
call out_str
ret

# Function call: name(arg0, arg1, ...)
:pp_call
push r12
call next_tok                # consume '('
movi r12, 0                  # arg count
ld64 rax, [r15+0x10]
cmpi rax, 11                 # ')'
je ppc_do_call
:ppc_arg_l
# Optional call-site convention keyword: let / inout / sink
ld64 rax, [r15+0x10]
cmpi rax, 1
jne ppc_eval
ld64 rsi, [r15+0x58]
lea rdi, kw_let
call streq
cmpi rax, 1
je ppc_skip_c
ld64 rsi, [r15+0x58]
lea rdi, kw_inout
call streq
cmpi rax, 1
je ppc_skip_c
ld64 rsi, [r15+0x58]
lea rdi, kw_sink
call streq
cmpi rax, 1
jne ppc_eval
:ppc_skip_c
call next_tok
:ppc_eval
call parse_expr
lea rsi, s_push_rax
call out_str
addi r12, 1
ld64 rax, [r15+0x10]
cmpi rax, 14                 # ','
jne ppc_do_call
call next_tok
jmp ppc_arg_l
:ppc_do_call
ld64 rax, [r15+0x10]
cmpi rax, 11
jne ppc_emit
call next_tok                # consume ')'
:ppc_emit
lea rsi, s_call_fn_pfx
call out_str
mov rsi, rsp
addi rsi, 8                  # skip saved r12 -> points to 32B name
call out_str
movi rax, 10
call out_ch
cmpi r12, 0
je ppc_done
lea rsi, s_addi_rsp
call out_str
mov rax, r12
shli rax, 3
call out_int
movi rax, 10
call out_ch
:ppc_done
pop r12
addi rsp, 32
ret

# Struct literal: `Name { f1: e1, f2: e2 }` -> bump-allocates 64B via fn_rt_alloc, stores fields, returns ptr in rax!
:pp_struct_lit
call next_tok                # consume '{'
# Allocate 64 bytes (up to 8 fields of i64) via fn_rt_alloc(64)
lea rsi, s_alloc_struct
call out_str
# Ptr is now pushed on stack at [rsp+0]
:psl_loop
ld64 rax, [r15+0x10]
cmpi rax, 13                 # '}'
je psl_end
cmpi rax, 0
je psl_end
ld64 rsi, [r15+0x58]
call fld_find                # rax = byte offset
push rax
call next_tok                # consume field name
ld64 rax, [r15+0x10]
cmpi rax, 16                 # ':'
jne psl_val
call next_tok
:psl_val
call parse_expr              # field value in rax
lea rsi, s_ld_rbx_rsp0
call out_str
pop rdx
lea rsi, s_st_rbx
call out_str
mov rax, rdx
call out_int
lea rsi, s_st_rax_nl
call out_str
ld64 rax, [r15+0x10]
cmpi rax, 14                 # ','
jne psl_loop
call next_tok
jmp psl_loop
:psl_end
ld64 rax, [r15+0x10]
cmpi rax, 13
jne psl_pop
call next_tok
:psl_pop
lea rsi, s_pop_rax
call out_str
addi rsp, 32
ret

:pp_zero
lea rsi, s_movi_rax_0
call out_str
ret

# =============================================================================
# Keywords & Emitted Assembly Templates
# =============================================================================
:kw_api      .ascii "api\0"
:kw_impl     .ascii "impl\0"
:kw_import   .ascii "import\0"
:kw_pub      .ascii "pub\0"
:kw_priv     .ascii "priv\0"
:kw_struct   .ascii "struct\0"
:kw_fn       .ascii "fn\0"
:kw_let      .ascii "let\0"
:kw_var      .ascii "var\0"
:kw_inout    .ascii "inout\0"
:kw_sink     .ascii "sink\0"
:kw_if       .ascii "if\0"
:kw_else     .ascii "else\0"
:kw_while    .ascii "while\0"
:kw_loop     .ascii "loop\0"
:kw_break    .ascii "break\0"
:kw_continue .ascii "continue\0"
:kw_return   .ascii "return\0"
:kw_true     .ascii "true\0"
:kw_false    .ascii "false\0"

:s_i64_min      .ascii "-9223372036854775808\0"
:s_fn_lbl_pfx   .ascii ":fn_\0"
:s_call_fn_pfx  .ascii "call fn_\0"
:s_fn_prolog    .ascii "push rbp\nmov rbp, rsp\nsubi rsp, 512\n\0"
:s_fn_epilog    .ascii "mov rsp, rbp\npop rbp\nret\n\0"
:s_st_rbp       .ascii "st64 [rbp\0"
:s_st_rbx       .ascii "st64 [rbx+\0"
:s_st_rax_nl    .ascii "], rax\n\0"
:s_ld_rax_rbp   .ascii "ld64 rax, [rbp\0"
:s_ld_rbx_rbp   .ascii "ld64 rbx, [rbp\0"
:s_ld_field     .ascii "ld64 rax, [rax+\0"
:s_ld_rbx_rsp0  .ascii "ld64 rbx, [rsp+0]\n\0"
:s_rbr_nl       .ascii "]\n\0"
:s_movi_rax     .ascii "movi rax, \0"
:s_movi_rax_0   .ascii "movi rax, 0\n\0"
:s_movi_rax_1   .ascii "movi rax, 1\n\0"
:s_mov_rbx_rax  .ascii "mov rbx, rax\n\0"
:s_push_rax     .ascii "push rax\n\0"
:s_pop_rax      .ascii "pop rax\n\0"
:s_addi_rsp     .ascii "addi rsp, \0"
:s_jmp          .ascii "jmp \0"
:s_cmp_zero_je  .ascii "cmpi rax, 0\nje \0"
:s_or_sc_1      .ascii "cmpi rax, 0\nsetne rax\ncmpi rax, 0\njne \0"
:s_and_sc_1     .ascii "cmpi rax, 0\nsetne rax\ncmpi rax, 0\nje \0"
:s_norm_bool    .ascii "cmpi rax, 0\nsetne rax\n\0"
:s_add_trap     .ascii "add rax, rbx\njo __trap_overflow\n\0"
:s_sub_trap     .ascii "sub rax, rbx\njo __trap_overflow\n\0"
:s_bin_add_trap .ascii "mov rbx, rax\npop rax\nadd rax, rbx\njo __trap_overflow\n\0"
:s_bin_sub_trap .ascii "mov rbx, rax\npop rax\nsub rax, rbx\njo __trap_overflow\n\0"
:s_bin_add_wrap .ascii "mov rbx, rax\npop rax\nadd rax, rbx\n\0"
:s_bin_sub_wrap .ascii "mov rbx, rax\npop rax\nsub rax, rbx\n\0"
:s_bin_mul_trap .ascii "mov rbx, rax\npop rax\nimul rax, rbx\njo __trap_overflow\n\0"
:s_bin_mul_wrap .ascii "mov rbx, rax\npop rax\nimul rax, rbx\n\0"
:s_bin_div_trap .ascii "mov rbx, rax\npop rax\ncall __rt_div_trap\n\0"
:s_bin_rem_trap .ascii "mov rbx, rax\npop rax\ncall __rt_rem_trap\n\0"
:s_bin_and      .ascii "mov rbx, rax\npop rax\nand rax, rbx\n\0"
:s_bin_or       .ascii "mov rbx, rax\npop rax\nor rax, rbx\n\0"
:s_bin_xor      .ascii "mov rbx, rax\npop rax\nxor rax, rbx\n\0"
:s_bin_shl      .ascii "mov rcx, rax\npop rax\nshl rax, cl\n\0"
:s_bin_sar      .ascii "mov rcx, rax\npop rax\nsar rax, cl\n\0"
:s_bin_eq       .ascii "mov rbx, rax\npop rax\ncmp rax, rbx\nsete rax\n\0"
:s_bin_ne       .ascii "mov rbx, rax\npop rax\ncmp rax, rbx\nsetne rax\n\0"
:s_bin_lt       .ascii "mov rbx, rax\npop rax\ncmp rax, rbx\nsetl rax\n\0"
:s_bin_le       .ascii "mov rbx, rax\npop rax\ncmp rax, rbx\nsetle rax\n\0"
:s_bin_gt       .ascii "mov rbx, rax\npop rax\ncmp rax, rbx\nsetg rax\n\0"
:s_bin_ge       .ascii "mov rbx, rax\npop rax\ncmp rax, rbx\nsetge rax\n\0"
:s_un_neg_trap  .ascii "neg rax\njo __trap_overflow\n\0"
:s_un_not       .ascii "cmpi rax, 0\nsete rax\n\0"
:s_un_bnot      .ascii "not rax\n\0"
:s_alloc_struct .ascii "movi rax, 64\npush rax\ncall fn_rt_alloc\naddi rsp, 8\npush rax\n\0"
:s_bss_footer   .ascii ":__prog_bss\n.zero 16\n\0"

# Minimal Syscall-Only Runtime Prologue emitted into every ARVEL-Min program:
#   - _start: init brk heap, call fn_main, print 0x%016llx\n, exit(0)
#   - __trap_overflow (exit 101), __trap_div_zero (exit 102)
#   - __rt_div_trap, __rt_rem_trap (checks rhs==0 -> 102, INT64_MIN/-1 -> 101)
#   - fn_rt_print_i64, fn_rt_print_u64_hex, fn_rt_read_byte, fn_rt_write_byte
#   - fn_rt_alloc (Linux SYS_brk bump allocator), fn_rt_load_u8, fn_rt_store_u8,
#     fn_rt_load_i64, fn_rt_store_i64
:s_rt_prologue
.ascii "# ARVEL-Min Compiled Output (Zero libc, Direct Linux x86-64 Syscalls)\n"
.ascii ":_start\n"
.ascii "movi rax, 12\nmovi rdi, 0\nsyscall\n"
.ascii "lea rbx, __heap_cur\nst64 [rbx+0], rax\nst64 [rbx+8], rax\n"
.ascii "call fn_main\n"
.ascii "push rax\ncall fn_rt_print_u64_hex\naddi rsp, 8\n"
.ascii "movi rax, 60\nmovi rdi, 0\nsyscall\n"
.ascii ":__heap_cur\n.quad 0\n.quad 0\n"
.ascii ":__trap_overflow\nmovi rax, 60\nmovi rdi, 101\nsyscall\n"
.ascii ":__trap_div_zero\nmovi rax, 60\nmovi rdi, 102\nsyscall\n"
.ascii ":__rt_div_trap\ncmpi rbx, 0\nje __trap_div_zero\n"
.ascii "movi rcx, -9223372036854775808\ncmp rax, rcx\njne __div_ok\n"
.ascii "cmpi rbx, -1\nje __trap_overflow\n"
.ascii ":__div_ok\ncqo\nidiv rbx\nret\n"
.ascii ":__rt_rem_trap\ncmpi rbx, 0\nje __trap_div_zero\n"
.ascii "movi rcx, -9223372036854775808\ncmp rax, rcx\njne __rem_ok\n"
.ascii "cmpi rbx, -1\nje __trap_overflow\n"
.ascii ":__rem_ok\ncqo\nidiv rbx\nmov rax, rdx\nret\n"
.ascii ":fn_rt_alloc\npush rbp\nmov rbp, rsp\n"
.ascii "ld64 rcx, [rbp+16]\ncmpi rcx, 8\njge __al_ok\nmovi rcx, 8\n:__al_ok\n"
.ascii "addi rcx, 7\nmovi rdx, -8\nand rcx, rdx\n"
.ascii "lea r8, __heap_cur\nld64 r9, [r8+0]\nld64 r10, [r8+8]\n"
.ascii "mov r11, r9\nadd r11, rcx\n"
.ascii "cmp r11, r10\njle __al_ret\n"
.ascii "mov rdi, r11\naddi rdi, 65536\npush r11\nmovi rax, 12\nsyscall\npop r11\n"
.ascii "st64 [r8+8], rax\n"
.ascii ":__al_ret\nst64 [r8+0], r11\nmov rax, r9\npop rbp\nret\n"
.ascii ":fn_rt_load_u8\nld64 rcx, [rsp+8]\nld8 rax, [rcx+0]\nret\n"
.ascii ":fn_rt_store_u8\nld64 rcx, [rsp+16]\nld64 rax, [rsp+8]\nst8 [rcx+0], rax\nmovi rax, 0\nret\n"
.ascii ":fn_rt_load_i64\nld64 rcx, [rsp+8]\nld64 rax, [rcx+0]\nret\n"
.ascii ":fn_rt_store_i64\nld64 rcx, [rsp+16]\nld64 rax, [rsp+8]\nst64 [rcx+0], rax\nmovi rax, 0\nret\n"
.ascii ":fn_rt_read_byte\nsubi rsp, 16\nmovi rax, 0\nmovi rdi, 0\nmov rsi, rsp\nmovi rdx, 1\nsyscall\n"
.ascii "cmpi rax, 0\njle __rb_eof\nld8 rax, [rsp+0]\naddi rsp, 16\nret\n"
.ascii ":__rb_eof\nmovi rax, -1\naddi rsp, 16\nret\n"
.ascii ":fn_rt_write_byte\nld64 rax, [rsp+8]\nsubi rsp, 16\nst8 [rsp+0], rax\n"
.ascii "movi rax, 1\nmovi rdi, 1\nmov rsi, rsp\nmovi rdx, 1\nsyscall\n"
.ascii "addi rsp, 16\nmovi rax, 0\nret\n"
.ascii ":fn_rt_write_err_byte\nld64 rax, [rsp+8]\nsubi rsp, 16\nst8 [rsp+0], rax\n"
.ascii "movi rax, 1\nmovi rdi, 2\nmov rsi, rsp\nmovi rdx, 1\nsyscall\n"
.ascii "addi rsp, 16\nmovi rax, 0\nret\n"
.ascii ":fn_rt_exit\nld64 rdi, [rsp+8]\nmovi rax, 60\nsyscall\n"
.ascii ":fn_rt_print_u64_hex\npush rbp\nmov rbp, rsp\nsubi rsp, 32\n"
.ascii "ld64 r8, [rbp+16]\n"
.ascii "movi rax, 48\nst8 [rsp+0], rax\nmovi rax, 120\nst8 [rsp+1], rax\n"
.ascii "movi rcx, 15\n:__ph_l\n"
.ascii "mov rax, r8\nmovi rdx, 15\nand rax, rdx\n"
.ascii "cmpi rax, 10\njl __ph_d\naddi rax, 87\njmp __ph_s\n"
.ascii ":__ph_d\naddi rax, 48\n:__ph_s\n"
.ascii "mov r9, rsp\nadd r9, rcx\nst8 [r9+2], rax\n"
.ascii "shri r8, 4\nsubi rcx, 1\ncmpi rcx, 0\njge __ph_l\n"
.ascii "movi rax, 10\nst8 [rsp+18], rax\n"
.ascii "movi rax, 1\nmovi rdi, 1\nmov rsi, rsp\nmovi rdx, 19\nsyscall\n"
.ascii "movi rax, 0\nmov rsp, rbp\npop rbp\nret\n"
.ascii ":fn_rt_print_i64\npush rbp\nmov rbp, rsp\nsubi rsp, 48\n"
.ascii "ld64 rax, [rbp+16]\nmovi r10, 0\n"
.ascii "cmpi rax, 0\njge __pi_p\nmovi r10, 1\nneg rax\n"
.ascii ":__pi_p\nmovi r9, 31\nmovi rdx, 10\nst8 [rsp+31], rdx\n"
.ascii "cmpi rax, 0\njne __pi_l\nsubi r9, 1\nmovi rcx, 48\nmov r11, rsp\nadd r11, r9\nst8 [r11+0], rcx\njmp __pi_sgn\n"
.ascii ":__pi_l\ncmpi rax, 0\nje __pi_sgn\nmovi rbx, 10\ncqo\nidiv rbx\naddi rdx, 48\n"
.ascii "subi r9, 1\nmov r11, rsp\nadd r11, r9\nst8 [r11+0], rdx\njmp __pi_l\n"
.ascii ":__pi_sgn\ncmpi r10, 0\nje __pi_w\nsubi r9, 1\nmovi rcx, 45\nmov r11, rsp\nadd r11, r9\nst8 [r11+0], rcx\n"
.ascii ":__pi_w\nmov rsi, rsp\nadd rsi, r9\nmovi rdx, 32\nsub rdx, r9\n"
.ascii "movi rax, 1\nmovi rdi, 1\nsyscall\n"
.ascii "movi rax, 0\nmov rsp, rbp\npop rbp\nret\n\0"

# =============================================================================
# BSS Start (4 MB zero-initialized space provided by arvel-asm PT_LOAD p_memsz)
# =============================================================================
:bss_start
.zero 16
