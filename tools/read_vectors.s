@ Assemble with: arm-none-eabi-as -mcpu=arm7tdmi
	.arm
	ldr	r0, =0xE01FC040		@ MEMMAP
	mov	r1, #1			@ user flash at address 0
	strb	r1, [r0]
	ldr	r2, =0xE000C000		@ UART0
	mov	r3, #0
next:
	ldrb	r4, [r3], #1
wait:
	ldrb	r5, [r2, #0x14]		@ U0LSR
	tst	r5, #0x20		@ THRE
	beq	wait
	strb	r4, [r2]
	cmp	r3, #64
	blt	next
done:
	b	done
	.ltorg
