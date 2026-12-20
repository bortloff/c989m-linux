// SPDX-License-Identifier: GPL-2.0-only
/*
 * Cloud Nine C989M (ErgoFS) — HID-BPF F13..F24 report descriptor fixup.
 *
 * Hardware provenance (*Works On My Machine / YMMV*): proven on a single
 * retail Cloud Nine C989M unit (SONiX 0c45:8006, firmware 1.82.0.0, SN32F248B).
 * Other production batches or the sibling 0c45:8009 PID are untested.
 */
#include "vmlinux.h"
#include "hid_bpf.h"
#include "hid_bpf_helpers.h"
#include <bpf/bpf_tracing.h>

#ifndef EINVAL
#define EINVAL 22
#endif

#define VID_SONIX 0x0C45
#define PID_C989M 0x8006

HID_BPF_CONFIG(
	HID_DEVICE(BUS_USB, HID_GROUP_ANY, VID_SONIX, PID_C989M)
);

/*
 * Interface 00 report descriptor (79 bytes):
 *   0x34: 26 ff 00  Logical Maximum (255)
 *   0x37: 05 07     Usage Page (Keyboard/Keypad)
 *   0x39: 19 00     Usage Minimum (0)
 *   0x3b: 2a 65 00  Usage Maximum (101) -> patch byte 60 to 0xff for F13..F24
 */
SEC("struct_ops/hid_rdesc_fixup")
int BPF_PROG(c989m_fix_rdesc, struct hid_bpf_ctx *hctx)
{
	if (hctx->size != 79)
		return 0;

	__u8 *data = hid_bpf_get_data(hctx, 0 /* offset */, 79 /* size */);

	if (!data)
		return 0;

	if (data[59] == 0x2a && data[60] == 0x65 && data[61] == 0x00)
		data[60] = 0xff;

	return 0;
}

HID_BPF_OPS(c989m) = {
	.hid_rdesc_fixup = (void *)c989m_fix_rdesc,
};

SEC("syscall")
int probe(struct hid_bpf_probe_args *ctx)
{
	if (ctx->rdesc_size == 79 &&
	    ctx->rdesc[59] == 0x2a &&
	    ctx->rdesc[60] == 0x65 &&
	    ctx->rdesc[61] == 0x00)
		ctx->retval = 0;
	else
		ctx->retval = -EINVAL;

	return 0;
}

char _license[] SEC("license") = "GPL";
