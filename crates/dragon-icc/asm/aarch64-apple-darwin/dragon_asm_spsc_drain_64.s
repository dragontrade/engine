Lfunc_begin:
	stp	x29, x30, [sp, #-16]!
	mov	x29, sp
	ldp	x11, x10, [x0, #8]
	cmp	x11, x10
	b.ne	LBB
	ldp	x8, x11, [x0]
	ldapur	x10, [x8, #128]
	str	x10, [x0, #16]
	cmp	x11, x10
	b.ne	LBB
	mov	x8, #0
	b	LBB
LBB:
	ldr	x12, [x0]
	cmp	x10, x11
	b.ne	LBB
	mov	x8, #0
	b	LBB
LBB:
	mov	x8, #0
	ldr	x13, [x12, #384]
	ldr	x1, [x12, #400]
LBB:
	and	x9, x11, x13
	cmp	x9, x1
	b.hs	LBB
	ldr	x14, [x12, #392]
	lsl	x9, x9, #6
	ldr	x9, [x14, x9]
	add	x8, x9, x8
	add	x11, x11, #1
	cmp	x10, x11
	b.ne	LBB
LBB:
	str	x10, [x0, #8]
	add	x9, x12, #256
	stlr	x10, [x9]
LBB:
	mov	x0, x8
	ldp	x29, x30, [sp], #16
	ret
LBB:
Ltmp:
Lloh:
	adrp	x2, l_anon.557f9554e0e781939e02cc6521c90f13.1@PAGE
Lloh:
	add	x2, x2, l_anon.557f9554e0e781939e02cc6521c90f13.1@PAGEOFF
	mov	x0, x9
	bl	__RNvNtCs6sq8b9ugfBC_4core9panicking18panic_bounds_check
Ltmp:
	brk	#0x1
LBB:
Ltmp:
	bl	__RNvNtCs6sq8b9ugfBC_4core9panicking19panic_cannot_unwind
	.loh AdrpAdd	Lloh, Lloh
Lfunc_end:
