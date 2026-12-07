# Pinch64 M1 input, video and audio diagnostic.
# SPDX-License-Identifier: GPL-3.0-or-later
# Original work authored for Pinch64; see README.md in this directory.
#
# Big-endian MIPS III (VR4300 subset). Loaded at physical RDRAM 0x00001000 and
# entered at KSEG1 virtual 0xA0001000 (uncached, unmapped). All memory and
# device accesses go through KSEG1, so no cache or TLB state is involved.
#
# Each frame the program reads controller 1 with a PIF joybus "read buttons"
# command (0x01) through SI DMA, fills a 320x240 RGBA5551 framebuffer whose
# top-left quadrant colour comes from the buttons, queues one AI DMA of a fixed
# square-wave buffer once the AI is idle, and waits for the VI to reach
# half-line 2 again. After the second frame's field wait it waits for the AI to
# go idle and passes `done` exactly once. The frame counter then latches, and
# frames keep running without reaching `done` again.
#
# Registers use numeric names; comments use O32 names (r8 = t0 ... r23 = s7).
# Register roles that persist across the frame loop:
#   s0 ($16) frame counter     s1 ($17) VI base 0xA4400000
#   s2 ($18) AI base 0xA4500000  s3 ($19) SI base 0xA4800000
#   s4 ($20) PIF RAM address 0x1FC007C0, as written to the SI
#   s5 ($21) result base 0xA0002000

        .set noreorder
        .set noat
        .text
        .globl start
start:
        lui     $17, 0xA440             # s1 = VI registers
        lui     $18, 0xA450             # s2 = AI registers
        lui     $19, 0xA480             # s3 = SI registers
        lui     $20, 0x1FC0
        ori     $20, $20, 0x07C0        # s4 = PIF RAM physical 0x1FC007C0
        lui     $21, 0xA000
        ori     $21, $21, 0x2000        # s5 = result area (physical 0x2000)
        addu    $16, $0, $0             # s0 = frames completed

# Audio buffer: 512 stereo frames of signed 16-bit big-endian PCM at physical
# 0x00010000. Each frame is one word: first halfword, then second halfword.
# Frames alternate every 32 between 0x1000/0x0800 and 0xF000/0xF800.
        lui     $8, 0xA001              # t0 = buffer (physical 0x00010000)
        lui     $9, 0x1000
        ori     $9, $9, 0x0800          # t1 = current frame word 0x10000800
        lui     $10, 0xE000
        ori     $10, $10, 0xF000        # t2 = 0xE000F000 (toggles t1)
        addiu   $11, $0, 16             # t3 = half-periods remaining
half:
        addiu   $12, $0, 32             # t4 = frames in this half-period
frame_word:
        sw      $9, 0($8)
        addiu   $12, $12, -1
        bne     $12, $0, frame_word
        addiu   $8, $8, 4               # delay slot: next frame
        addiu   $11, $11, -1
        bne     $11, $0, half
        xor     $9, $9, $10             # delay slot: toggle polarity

# AI rate: DACRATE = 1520 (VI clock / 1521), BITRATE = 15. DMA is enabled
# once here, before any AI_LENGTH write; each frame then writes only the
# address and length.
        addiu   $8, $0, 1520
        sw      $8, 0x10($18)           # AI_DACRATE
        addiu   $8, $0, 15
        sw      $8, 0x14($18)           # AI_BITRATE
        addiu   $8, $0, 1
        sw      $8, 0x08($18)           # AI_CONTROL   = DMA enable

# VI: NTSC non-interlaced timing with a 320x240 active area (H 0x80..0x1C0
# pixels, V 0x25..0x205 half-lines) shown 1:1 (both scales 0x400) from a
# 320-wide 16-bit framebuffer at physical 0x00100000. VI_CTRL is written last.
# VI_V_INTR and VI_V_CURRENT are not written.
        lui     $8, 0x03E5
        ori     $8, $8, 0x2239
        sw      $8, 0x14($17)           # VI_BURST     = 0x03E52239
        addiu   $8, $0, 0x020D
        sw      $8, 0x18($17)           # VI_V_SYNC    = 0x0000020D
        addiu   $8, $0, 0x0C15
        sw      $8, 0x1C($17)           # VI_H_SYNC    = 0x00000C15
        lui     $8, 0x0C15
        ori     $8, $8, 0x0C15
        sw      $8, 0x20($17)           # VI_H_SYNC_LEAP = 0x0C150C15
        lui     $8, 0x0080
        ori     $8, $8, 0x01C0
        sw      $8, 0x24($17)           # VI_H_VIDEO   = 0x008001C0
        lui     $8, 0x0025
        ori     $8, $8, 0x0205
        sw      $8, 0x28($17)           # VI_V_VIDEO   = 0x00250205
        lui     $8, 0x000E
        ori     $8, $8, 0x0204
        sw      $8, 0x2C($17)           # VI_V_BURST   = 0x000E0204
        lui     $8, 0x0010
        sw      $8, 0x04($17)           # VI_ORIGIN    = 0x00100000
        addiu   $8, $0, 320
        sw      $8, 0x08($17)           # VI_WIDTH     = 320
        addiu   $8, $0, 0x0400
        sw      $8, 0x30($17)           # VI_X_SCALE   = 0x00000400
        addiu   $8, $0, 0x0400
        sw      $8, 0x34($17)           # VI_Y_SCALE   = 0x00000400
        addiu   $8, $0, 0x0302
        sw      $8, 0x00($17)           # VI_CTRL      = 0x00000302

# PIF command block in RDRAM at physical 0x00003000 (64 bytes, 8-byte
# aligned), copied to PIF RAM by SI DMA each frame:
#   word 0  01 04 01 00   send 1 byte, receive 4, command 0x01, receive area
#   word 1  00 00 00 FE   rest of receive area, end of commands
#   2..14   00 00 00 00
#   word 15 00 00 00 01   PIF command byte: run joybus
        lui     $8, 0xA000
        ori     $8, $8, 0x3000          # t0 = command block (KSEG1)
        lui     $9, 0x0104
        ori     $9, $9, 0x0100
        sw      $9, 0($8)               # word 0
        addiu   $9, $0, 0x00FE
        sw      $9, 4($8)               # word 1
        addiu   $10, $0, 13             # t2 = zero words 2..14
        addiu   $8, $8, 8
zero_word:
        sw      $0, 0($8)
        addiu   $10, $10, -1
        bne     $10, $0, zero_word
        addiu   $8, $8, 4               # delay slot
        addiu   $9, $0, 1
        sw      $9, 0($8)               # word 15 = 0x00000001

frame:
# Controller 1 read. Each SI access waits until SI_STATUS reports neither DMA
# nor I/O busy. Write DMA: RDRAM 0x3000 -> PIF RAM. Read DMA: PIF RAM -> RDRAM
# 0x3040. The read request is the controller sample.
        addiu   $10, $0, 3              # t2 = SI busy mask
si_idle_1:
        lw      $8, 0x18($19)           # SI_STATUS
        and     $8, $8, $10
        bne     $8, $0, si_idle_1
        nop
        addiu   $8, $0, 0x3000
        sw      $8, 0x00($19)           # SI_DRAM_ADDR     = 0x00003000
        sw      $20, 0x10($19)          # SI_PIF_AD_WR64B  = 0x1FC007C0
si_idle_2:
        lw      $8, 0x18($19)
        and     $8, $8, $10
        bne     $8, $0, si_idle_2
        nop
        addiu   $8, $0, 0x3040
        sw      $8, 0x00($19)           # SI_DRAM_ADDR     = 0x00003040
        sw      $20, 0x04($19)          # SI_PIF_AD_RD64B  = 0x1FC007C0 (sample)
si_idle_3:
        lw      $8, 0x18($19)
        and     $8, $8, $10
        bne     $8, $0, si_idle_3
        nop
        lw      $2, 0x1040($21)         # v0 = 01 04 01 b0  (b0 = A B Z St U D L R)
        lw      $3, 0x1044($21)         # v1 = b1 x  y  FE  (b1 = rst - L R CU CD CL CR)

# Record the raw words: frame 0 at 0x2000/0x2004, frame 1 and later at
# 0x2008/0x200C.
        beq     $16, $0, first_slot
        addu    $15, $21, $0            # delay slot: t7 = slot 0x2000
        addiu   $15, $21, 8             # t7 = slot 0x2008
first_slot:
        sw      $2, 0($15)
        sw      $3, 4($15)

# Top-left colour = (b0 << 8 | b1) | 1, as an RGBA5551 pixel; t8 holds it twice.
        andi    $24, $2, 0x00FF
        sll     $24, $24, 8
        srl     $25, $3, 24
        or      $24, $24, $25
        ori     $24, $24, 1
        sw      $24, 16($15)            # colour word at 0x2010 or 0x2018
        sll     $25, $24, 16
        or      $24, $24, $25           # t8 = colour:colour

# Fill: 240 rows of 160 words. Rows 0..119: left 80 words top-left colour,
# right 80 words 0xF801 (red). Rows 120..239: 0x07C1 (green) and 0x003F (blue).
        lui     $8, 0xA010              # t0 = framebuffer (physical 0x00100000)
        lui     $10, 0xF801
        ori     $10, $10, 0xF801        # t2 = red pair
        lui     $11, 0x07C1
        ori     $11, $11, 0x07C1        # t3 = green pair
        lui     $12, 0x003F
        ori     $12, $12, 0x003F        # t4 = blue pair
        addu    $13, $24, $0            # t5 = current left pair
        addu    $14, $10, $0            # t6 = current right pair
        addiu   $15, $0, 240            # t7 = rows remaining
row:
        addiu   $9, $0, 80
left:
        sw      $13, 0($8)
        addiu   $9, $9, -1
        bne     $9, $0, left
        addiu   $8, $8, 4
        addiu   $9, $0, 80
right:
        sw      $14, 0($8)
        addiu   $9, $9, -1
        bne     $9, $0, right
        addiu   $8, $8, 4
        addiu   $15, $15, -1
        addiu   $9, $0, 120
        bne     $15, $9, row_next
        nop
        addu    $13, $11, $0            # bottom half: green left
        addu    $14, $12, $0            #              blue right
row_next:
        bne     $15, $0, row
        nop

# Queue one AI DMA of the 2048-byte buffer once the AI is neither full nor
# busy, so at most one transfer is ever pending.
        lui     $10, 0xC000             # t2 = AI full | busy mask
ai_idle_1:
        lw      $8, 0x0C($18)           # AI_STATUS
        and     $8, $8, $10
        bne     $8, $0, ai_idle_1
        nop
        lui     $8, 0x0001
        sw      $8, 0x00($18)           # AI_DRAM_ADDR = 0x00010000
        addiu   $8, $0, 2048
        sw      $8, 0x04($18)           # AI_LENGTH    = 2048

# Count completed frames: 1 after the first, 2 after the second. After `done`
# the counter is latched at 3 and no longer counts.
        addiu   $9, $0, 3
        beq     $16, $9, field          # latched: leave the counter alone
        nop
        addiu   $16, $16, 1

# Wait for a new field: leave half-line 2, then reach it again.
field:
        addiu   $9, $0, 2
leave_line:
        lw      $8, 0x10($17)           # VI_V_CURRENT
        beq     $8, $9, leave_line
        nop
reach_line:
        lw      $8, 0x10($17)
        bne     $8, $9, reach_line
        nop
        bne     $16, $9, frame          # every frame except the second
        nop

# Second frame, after its field wait: wait until the AI is neither full nor
# busy, then pass `done`.
ai_idle_2:
        lw      $8, 0x0C($18)
        and     $8, $8, $10
        bne     $8, $0, ai_idle_2
        nop
        addiu   $8, $0, 0x600D
        sw      $8, 0x20($21)           # [0x2020] = completion sentinel
done:
        nop                             # completion: about to execute this
        addiu   $16, $0, 3              # latch: `done` is never reached again
        beq     $0, $0, frame
        nop
