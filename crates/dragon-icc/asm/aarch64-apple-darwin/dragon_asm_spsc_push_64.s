Lfunc_begin:
	stp	x29, x30, [sp, #-16]!
	mov	x29, sp
	ldp	x10, x9, [x0, #8]
	ldr	x11, [x0]
	ldr	x8, [x11, #384]
	add	x12, x8, #1
	sub	x9, x10, x9
	cmp	x9, x12
	b.ne	LBB
	add	x8, x11, #256
	ldapr	x9, [x8]
	str	x9, [x0, #16]
	ldp	x11, x10, [x0]
	ldr	x8, [x11, #384]
	add	x12, x8, #1
	sub	x9, x10, x9
	cmp	x9, x12
	b.ne	LBB
	mov	w0, #0
	b	LBB
LBB:
	and	x8, x10, x8
	ldr	x9, [x11, #400]
	cmp	x8, x9
	b.hs	LBB
	ldr	x9, [x11, #392]
	add	x8, x9, x8, lsl #6
	ldp	q0, q1, [x1]
	stp	q0, q1, [x8]
	ldp	q0, q1, [x1, #32]
	stp	q0, q1, [x8, #32]
	add	x8, x10, #1
	str	x8, [x0, #8]
	stlur	x8, [x11, #128]
	mov	w0, #1
LBB:
	ldp	x29, x30, [sp], #16
	ret
LBB:
Ltmp:
Lloh:
	adrp	x2, l_anon.557f9554e0e781939e02cc6521c90f13.2@PAGE
Lloh:
	add	x2, x2, l_anon.557f9554e0e781939e02cc6521c90f13.2@PAGEOFF
	mov	x0, x8
	mov	x1, x9
	bl	__RNvNtCs6sq8b9ugfBC_4core9panicking18panic_bounds_check
Ltmp:
	brk	#0x1
LBB:
Ltmp:
	bl	__RNvNtCs6sq8b9ugfBC_4core9panicking19panic_cannot_unwind
	.loh AdrpAdd	Lloh, Lloh
Lfunc_end:
