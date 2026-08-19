Lfunc_begin:
	ldr	x8, [x0]
	add	x9, x8, #1
	str	x9, [x0]
	dmb	ish
	ldp	x10, x9, [x1]
	str	x10, [x0, #8]
	str	x9, [x0, #16]
	ldp	x10, x9, [x1, #16]
	str	x10, [x0, #24]
	str	x9, [x0, #32]
	ldp	x10, x9, [x1, #32]
	str	x10, [x0, #40]
	str	x9, [x0, #48]
	ldp	x10, x9, [x1, #48]
	str	x10, [x0, #56]
	str	x9, [x0, #64]
	add	x8, x8, #2
	stlr	x8, [x0]
	ret
Lfunc_end:
