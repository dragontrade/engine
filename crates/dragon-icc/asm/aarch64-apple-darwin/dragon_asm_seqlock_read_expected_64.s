Lfunc_begin:
	ldapr	x8, [x0]
LBB:
	cmp	x8, x1
	b.lo	LBB
	b.hi	LBB
	ldr	x10, [x0, #8]
	ldr	x9, [x0, #16]
	stp	x10, x9, [x2]
	ldr	x10, [x0, #24]
	ldr	x9, [x0, #32]
	stp	x10, x9, [x2, #16]
	ldr	x10, [x0, #40]
	ldr	x9, [x0, #48]
	stp	x10, x9, [x2, #32]
	ldr	x10, [x0, #56]
	ldr	x9, [x0, #64]
	stp	x10, x9, [x2, #48]
	dmb	ishld
	ldr	x9, [x0]
	cmp	x9, x8
	mov	x8, x9
	b.ne	LBB
	mov	w0, #0
	ret
LBB:
	mov	w0, #1
	ret
LBB:
	mov	w0, #2
	ret
Lfunc_end:
