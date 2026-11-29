// SPDX-License-Identifier: MIT OR Apache-2.0
#pragma once

// Caller holds the cable's loopback lock, and owns the pending MDL until the tap is unpublished.
// Never read the mapping: its owner can change even driver-owned fields through a second writable view.
inline ULONG NfTapState(const NF_RENDER_TAP* tap)
{
    return NF_VMIC_TAP_ATTACHED | (tap->Running ? NF_VMIC_TAP_RUNNING : 0u) |
        (tap->Running > 1 ? NF_VMIC_TAP_CONFLICT : 0u) | (tap->Protected ? NF_VMIC_TAP_PROTECTED : 0u);
}

inline VOID NfTapBegin(NF_RENDER_TAP* tap)
{
    WriteULongNoFence((volatile ULONG*)&tap->Header->Sequence, ++tap->Sequence);
    KeMemoryBarrier();
}

inline VOID NfTapEnd(NF_RENDER_TAP* tap, ULONG state)
{
    NF_VMIC_TAP_HEADER* h = tap->Header;
    if ((state & ~tap->LastState) & (NF_VMIC_TAP_CONFLICT | NF_VMIC_TAP_PROTECTED))
        tap->ValidFrom = tap->WriteFrame;
    tap->LastState = state;
    h->State = state;
    h->SampleFormat = tap->Format;
    h->PacketFrames = tap->Running ? tap->PacketFrames : 0;
    h->ValidFrom = tap->ValidFrom;
    h->WriteFrame = tap->WriteFrame;
    WriteULongRelease((volatile ULONG*)&h->Sequence, ++tap->Sequence);
    KeSetEvent(tap->Event, IO_NO_INCREMENT, FALSE);
}

inline VOID NfTapStateChanged(NF_RENDER_TAP* tap)
{
    if (tap->Header != NULL && NfTapState(tap) != tap->LastState)
    {
        ULONG state = NfTapState(tap);
        NfTapBegin(tap);
        NfTapEnd(tap, state);
    }
}
