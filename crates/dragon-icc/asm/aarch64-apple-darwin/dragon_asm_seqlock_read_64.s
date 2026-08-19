Lfunc_begin:
	b	LBB
LBB:
	isb
LBB:
	ldapr	x8, [x0]
	tbnz	w8, #0, LBB
	ldr	x10, [x0, #8]
	ldr	x9, [x0, #16]
	stp	x10, x9, [x1]
	ldr	x10, [x0, #24]
	ldr	x9, [x0, #32]
	stp	x10, x9, [x1, #16]
	ldr	x10, [x0, #40]
	ldr	x9, [x0, #48]
	stp	x10, x9, [x1, #32]
	ldr	x10, [x0, #56]
	ldr	x9, [x0, #64]
	stp	x10, x9, [x1, #48]
	dmb	ishld
	ldr	x9, [x0]
	cmp	x9, x8
	b.ne	LBB
	ret
Lfunc_end:
