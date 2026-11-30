/*++

    noise-filter (TODO 19, spike checks 4 and 5; the per-cable design). Original to noise-filter, not from Microsoft's sample:
    MIT OR Apache-2.0.

Module Name:

    Control.cpp

Abstract:

    Each cable's control device, which takes an app's capture ring for that cable (NF_VMIC_IOCTL_ATTACH) and hands out the
    cable's statistics (NF_VMIC_IOCTL_STATS). The protocol and its rules are Shared\nf_vmic.h; the capture side is
    CCaptureStreamEngine::AppRingCapturePass (Common\StreamEngine.cpp); the cable's state is Shared\Cable.h's, in its PnP
    device's context.

    All cables use one KMDF control device. Each cable publishes a namespace entry under its existing NT and DOS paths.
    A file open binds to this incarnation of the cable and its own I/O queue. Removing a cable unpublishes its names, purges
    its queue and drains callbacks before the PnP context goes. An old file retains the closed binding until the file dies.
    The audio paths do not consult this directory.

    The last PnP device's EvtCleanup deletes the shared control device, as required by Learn, Using Control Device Objects.
    A later first cable gets a new control device with a distinct internal name even if an old file is still open.

    Nothing here is pageable: the cancel routine runs at up to DISPATCH_LEVEL, and every function takes the ring's spin lock.

Environment:

    Kernel mode

--*/

#include "public.h"
#include "AppRing.h"
#include "RenderTap.h"
#include "cpp_utils.h"

//
// Interactive users may read aggregate diagnostics. ATTACH and the legacy engineering trace require write access.
//
DECLARE_CONST_UNICODE_STRING(g_NfVmicSddl, L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;IU)");

//
// Each control-device file object's context (zeroed by the framework). CleanedUp: its EvtFileCleanup has run, so no ring may be
// published on it any more (NfVmic_Attach says why). Set and read under its cable's app ring lock.
//
struct NF_CONTROL_CONTEXT;
typedef NF_CONTROL_CONTEXT* PNF_CONTROL_CONTEXT;

typedef struct _NF_VMIC_FILE_CONTEXT {
    PNF_CONTROL_CONTEXT Binding; // immutable after successful CREATE, referenced until framework file destruction
    BOOLEAN CleanedUp;
} NF_VMIC_FILE_CONTEXT, *PNF_VMIC_FILE_CONTEXT;

WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(NF_VMIC_FILE_CONTEXT, NfVmicGetFileContext);

//
// Installed in the directory while the binding is reachable. References own the nonpaged allocation. Rundown guards
// accesses to the PnP context and queue regardless of how long a file stays open after the cable is removed.
//
struct NF_CONTROL_CONTEXT {
    LIST_ENTRY      Entry;
    volatile LONG   References;
    WDFDEVICE       Device;
    WDFQUEUE        Queue;
    EX_RUNDOWN_REF  Rundown;
    PNF_CABLE       Cable;
    FAST_MUTEX      SnapshotLock; // passive callers only; never taken on the audio path
    ULONGLONG       SnapshotAt;
    NF_VMIC_DIAGNOSTICS Snapshot;
};

static WDFWAITLOCK g_LifetimeLock; // only AddDevice and PnP cleanup; never acquired by a control device callback
static WDFWAITLOCK g_DirectoryLock;
static LIST_ENTRY g_Bindings;
static ULONG g_PnpDevices;
static ULONGLONG g_ControlEpoch;
static WDFDEVICE g_ControlDevice;
static WDFQUEUE g_DispatchQueue;
static WCHAR g_ControlName[64];

static EVT_WDF_DEVICE_FILE_CREATE           NfVmic_EvtFileCreate;
static EVT_WDF_OBJECT_CONTEXT_DESTROY       NfVmic_EvtFileDestroy;
static EVT_WDF_IO_QUEUE_IO_DEVICE_CONTROL   NfVmic_RouteRequest;
static EVT_WDF_IO_QUEUE_IO_DEVICE_CONTROL   NfVmic_EvtIoDeviceControl;
static EVT_WDF_REQUEST_CANCEL               NfVmic_EvtRequestCancel;
static EVT_WDF_FILE_CLEANUP                 NfVmic_EvtFileCleanup;
static EVT_WDF_IO_IN_CALLER_CONTEXT         NfVmic_InCallerContext;
static EVT_WDF_REQUEST_CANCEL               NfVmic_CancelTap;

typedef struct _NF_TAP_REQUEST {
    PKEVENT Event;
} NF_TAP_REQUEST;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(NF_TAP_REQUEST, NfTapRequest);

static EVT_WDF_OBJECT_CONTEXT_CLEANUP NfTapReleaseEvent;

_Use_decl_annotations_
static VOID NfTapReleaseEvent(WDFOBJECT Object)
{
    PKEVENT event = NfTapRequest(Object)->Event;
    if (event != NULL)
    {
        ObDereferenceObject(event);
    }
}

// A HANDLE is meaningful only in the opener's process. Queue callbacks can run in a different process.
_Use_decl_annotations_
static VOID NfVmic_InCallerContext(WDFDEVICE Device, WDFREQUEST Request)
{
    WDF_REQUEST_PARAMETERS params;
    WDF_REQUEST_PARAMETERS_INIT(&params);
    WdfRequestGetParameters(Request, &params);
    NTSTATUS status = STATUS_SUCCESS;
    if (params.Type == WdfRequestTypeDeviceControl && params.Parameters.DeviceIoControl.IoControlCode == NF_VMIC_IOCTL_TAP)
    {
        if (WdfRequestGetRequestorMode(Request) != UserMode || KeGetCurrentIrql() != PASSIVE_LEVEL)
        {
            WdfRequestComplete(Request, STATUS_INVALID_DEVICE_REQUEST);
            return;
        }
        NF_VMIC_TAP_IN* input;
        size_t bytes;
        status = WdfRequestRetrieveInputBuffer(Request, sizeof(*input), (PVOID*)&input, &bytes);
        if (NT_SUCCESS(status))
        {
            if (input->Version != NF_VMIC_TAP_VERSION)
                status = STATUS_REVISION_MISMATCH;
            else if (bytes != sizeof(*input) || input->Magic != NF_VMIC_MAGIC || input->Bytes != sizeof(*input) || input->Reserved != 0)
                status = STATUS_INVALID_PARAMETER;
        }
        if (NT_SUCCESS(status))
        {
            WDF_OBJECT_ATTRIBUTES attributes;
            WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, NF_TAP_REQUEST);
            attributes.EvtCleanupCallback = NfTapReleaseEvent;
            NF_TAP_REQUEST* context;
            status = WdfObjectAllocateContext(Request, &attributes, (PVOID*)&context);
            if (NT_SUCCESS(status))
            {
                status = ObReferenceObjectByHandle((HANDLE)(ULONG_PTR)input->EventHandle, EVENT_MODIFY_STATE, *ExEventObjectType,
                                                   UserMode, (PVOID*)&context->Event, NULL);
            }
        }
    }
    if (NT_SUCCESS(status))
    {
        status = WdfDeviceEnqueueRequest(Device, Request);
    }
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(Request, status);
    }
}

//
// A file is bound to exactly one incarnation, including in callbacks that run during removal.
//
static
PNF_CONTROL_CONTEXT
NfVmic_ControlOfFile(
    _In_opt_ WDFFILEOBJECT File
)
{
    return File != NULL ? NfVmicGetFileContext(File)->Binding : NULL;
}

static void NfVmic_ReleaseBinding(PNF_CONTROL_CONTEXT Binding)
{
    if (InterlockedDecrement(&Binding->References) == 0)
    {
        ExFreePoolWithTag(Binding, DeviceDriverTag);
    }
}

_Use_decl_annotations_
static VOID NfVmic_EvtFileDestroy(WDFOBJECT File)
{
    PNF_CONTROL_CONTEXT binding = NfVmic_ControlOfFile((WDFFILEOBJECT)File);
    if (binding != NULL)
    {
        NfVmic_ReleaseBinding(binding);
    }
}

_Use_decl_annotations_
static VOID NfVmic_EvtFileCreate(WDFDEVICE Device, WDFREQUEST Request, WDFFILEOBJECT File)
{
    NTSTATUS status = STATUS_OBJECT_NAME_NOT_FOUND;
    PCUNICODE_STRING path = WdfFileObjectGetFileName(File);
    if (path != NULL && path->Length == (NF_CABLE_ID_CHARS + 1) * sizeof(WCHAR) && path->Buffer[0] == L'\\')
    {
        UNICODE_STRING id = *path;
        id.Buffer++;
        id.Length -= sizeof(WCHAR);
        id.MaximumLength = id.Length;
        WdfWaitLockAcquire(g_DirectoryLock, NULL);
        for (PLIST_ENTRY entry = g_Bindings.Flink; entry != &g_Bindings; entry = entry->Flink)
        {
            PNF_CONTROL_CONTEXT binding = CONTAINING_RECORD(entry, NF_CONTROL_CONTEXT, Entry);
            UNICODE_STRING cableId;
            RtlInitUnicodeString(&cableId, binding->Cable->IdText);
            if (binding->Device == Device && RtlEqualUnicodeString(&id, &cableId, TRUE))
            {
                InterlockedIncrement(&binding->References);
                NfVmicGetFileContext(File)->Binding = binding;
                status = STATUS_SUCCESS;
                break;
            }
        }
        WdfWaitLockRelease(g_DirectoryLock);
    }
    WdfRequestComplete(Request, status);
}

// The caller-context callback validated the TAP event before enqueuing to this default queue. Forward to the file's
// binding under its rundown guard. The per-cable purge rejects forwards once started and waits out any that won the race.
_Use_decl_annotations_
static VOID NfVmic_RouteRequest(WDFQUEUE Queue, WDFREQUEST Request, size_t OutputBytes, size_t InputBytes, ULONG Code)
{
    UNREFERENCED_PARAMETER(Queue);
    UNREFERENCED_PARAMETER(OutputBytes);
    UNREFERENCED_PARAMETER(InputBytes);
    UNREFERENCED_PARAMETER(Code);
    NTSTATUS status = STATUS_INVALID_DEVICE_STATE;
    PNF_CONTROL_CONTEXT binding = NfVmic_ControlOfFile(WdfRequestGetFileObject(Request));
    if (binding != NULL && ExAcquireRundownProtection(&binding->Rundown))
    {
        status = WdfRequestForwardToIoQueue(Request, binding->Queue);
        ExReleaseRundownProtection(&binding->Rundown);
        // This parallel, non-power-managed queue stops accepting requests only on removal. A forward racing purge sees
        // STATUS_WDF_BUSY, while a forward after rundown sees STATUS_INVALID_DEVICE_STATE. Both mean this file is retired.
        if (status == STATUS_WDF_BUSY) status = STATUS_INVALID_DEVICE_STATE;
    }
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(Request, status);
    }
}

// Called under the loopback lock. Completion afterwards can release the MDL and its request-owned event reference.
static VOID NfTapUnpublish(NF_RENDER_TAP* tap)
{
    NfTapBegin(tap);
    NfTapEnd(tap, 0);
    tap->Header = NULL;
    tap->Event = NULL;
    tap->Request = NULL;
    tap->File = NULL;
}

_Use_decl_annotations_
static VOID NfVmic_CancelTap(WDFREQUEST Request)
{
    PNF_CONTROL_CONTEXT control = NfVmic_ControlOfFile(WdfRequestGetFileObject(Request));
    if (control == NULL || !ExAcquireRundownProtection(&control->Rundown))
    {
        WdfRequestComplete(Request, STATUS_DEVICE_REMOVED);
        return;
    }
    PNF_APP_RING app = &control->Cable->Ring;
    KIRQL irql;
    KeAcquireSpinLock(&app->Lock, &irql);
    BOOLEAN removing = app->Removing;
    PLOOPBACK_RING loop = app->Loopback;
    KeAcquireSpinLockAtDpcLevel(&loop->Lock);
    if (loop->Tap.Request == Request)
    {
        NfTapUnpublish(&loop->Tap);
    }
    KeReleaseSpinLockFromDpcLevel(&loop->Lock);
    KeReleaseSpinLock(&app->Lock, irql);
    WdfRequestComplete(Request, removing ? STATUS_DEVICE_REMOVED : STATUS_CANCELLED);
    ExReleaseRundownProtection(&control->Rundown);
}

static VOID NfVmic_Tap(PNF_CABLE Cable, WDFREQUEST Request, size_t OutputBytes)
{
    if (OutputBytes != NF_VMIC_TAP_BYTES)
    {
        WdfRequestComplete(Request, STATUS_INVALID_BUFFER_SIZE);
        return;
    }
    PMDL mdl;
    NTSTATUS status = WdfRequestRetrieveOutputWdmMdl(Request, &mdl);
    if (!NT_SUCCESS(status) || mdl->Next != NULL || MmGetMdlByteCount(mdl) != OutputBytes || MmGetMdlByteOffset(mdl) != 0)
    {
        WdfRequestComplete(Request, NT_SUCCESS(status) ? STATUS_INVALID_PARAMETER : status);
        return;
    }
    NF_VMIC_TAP_HEADER* header = (NF_VMIC_TAP_HEADER*)MmGetSystemAddressForMdlSafe(mdl, NormalPagePriority | MdlMappingNoExecute);
    if (header == NULL)
    {
        WdfRequestComplete(Request, STATUS_INSUFFICIENT_RESOURCES);
        return;
    }
    PLOOPBACK_RING loop = Cable->Ring.Loopback;
    WDFFILEOBJECT file = WdfRequestGetFileObject(Request);
    KIRQL irql;
    KeAcquireSpinLock(&Cable->Ring.Lock, &irql);
    KeAcquireSpinLockAtDpcLevel(&loop->Lock);
    NF_RENDER_TAP* tap = &loop->Tap;
    if (Cable->Ring.Removing)
        status = STATUS_DEVICE_REMOVED;
    else if (NfVmicGetFileContext(file)->CleanedUp)
        status = STATUS_CANCELLED;
    else if (tap->Request != NULL)
        status = STATUS_DEVICE_BUSY;
    else
        status = WdfRequestMarkCancelableEx(Request, NfVmic_CancelTap);
    if (NT_SUCCESS(status))
    {
        tap->File = file;
        tap->Request = Request;
        tap->Event = NfTapRequest(Request)->Event;
        tap->Header = header;
        tap->Sequence = 0;
        tap->WriteFrame = tap->ValidFrom = 0;
        NfTapBegin(tap);
        header->Magic = NF_VMIC_MAGIC;
        header->Version = NF_VMIC_TAP_VERSION;
        RtlZeroMemory(header->Reserved, sizeof(header->Reserved));
        NfTapEnd(tap, NfTapState(tap));
    }
    KeReleaseSpinLockFromDpcLevel(&loop->Lock);
    KeReleaseSpinLock(&Cable->Ring.Lock, irql);
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(Request, status);
    }
}

//
// Unpublishes the attachment. Lock held. The ring stays mapped and locked until its request completes, so the last writes to
// the header here are safe; after this no capture pass can find the ring.
//
static
VOID
NfVmic_UnpublishLocked(
    _Inout_ PNF_APP_RING    Ring,
    _In_    ULONG           Reason
)
{
    if (Ring->Header != NULL)
    {
        NfVmicStore32(&Ring->Header->State, 0);
        NfVmicStore32(&Ring->Header->PacketFrames, 0);
    }

    // No reader writes this attachment's copy again: the skip log's spans still being filled in are settled as they stand.
    NfVmicAppRingSettleClaims(Ring, TRUE);

    Ring->Request = NULL;
    Ring->File = NULL;
    Ring->Header = NULL;
    Ring->Data = NULL;
    Ring->CapacityFrames = 0;
    Ring->AttachPid = 0;
    Ring->Reader = NULL;
    Ring->ReaderState = 0;
    Ring->ReaderPacketFrames = 0;

    Ring->Stats.Detaches++;
    switch (Reason)
    {
    case NF_APP_DETACH_CANCEL:  Ring->Stats.DetachCancel++;     break;
    case NF_APP_DETACH_CLEANUP: Ring->Stats.DetachCleanup++;    break;
    default:                    Ring->Stats.DetachRemoval++;    break;
    }
}

//
// The framework calls this when the pending ATTACH is cancelled: CancelIoEx, the issuing thread or process exiting, or the
// binding queue's purge when the cable goes (NfVmic_CableCleanup, with Removing set). It takes the lock before it completes the
// request, so a detach elsewhere that still finds the request published (and calls WdfRequestUnmarkCancelable under the same
// lock) can't race the completion. A removal completes with STATUS_DEVICE_REMOVED rather than STATUS_CANCELLED, so the app can
// tell it from its own cancel: it must then close its handles, since an open one keeps the driver loaded.
//
// Refused rundown protection (the cable is gone: after NfVmic_CableCleanup's wait, which the purge before it should keep any
// cancel from meeting), it still completes its request, as STATUS_DEVICE_REMOVED, and touches nothing else: a cancel routine
// that returned without completing would hang WdfIoQueuePurgeSynchronously.
//
_Use_decl_annotations_
static
VOID
NfVmic_EvtRequestCancel(
    WDFREQUEST Request
)
{
    PNF_CONTROL_CONTEXT control = NfVmic_ControlOfFile(WdfRequestGetFileObject(Request));
    PNF_APP_RING        ring;
    KIRQL               oldIrql;
    BOOLEAN             unpublished = FALSE;
    BOOLEAN             removing;

    if (control == NULL || !ExAcquireRundownProtection(&control->Rundown))
    {
        WdfRequestComplete(Request, STATUS_DEVICE_REMOVED);
        return;
    }
    ring = &control->Cable->Ring;

    KeAcquireSpinLock(&ring->Lock, &oldIrql);
    removing = ring->Removing;
    if (ring->Request == Request)
    {
        NfVmic_UnpublishLocked(ring, removing ? NF_APP_DETACH_REMOVAL : NF_APP_DETACH_CANCEL);
        unpublished = TRUE;
    }
    // Else a detach elsewhere took it first: WdfRequestUnmarkCancelable returned STATUS_CANCELLED there, so completing it is ours.
    KeReleaseSpinLock(&ring->Lock, oldIrql);

    if (unpublished)
    {
        DbgPrintEx(DPFLTR_IHVAUDIO_ID, DPFLTR_INFO_LEVEL, "AudioCodec: app ring detached (%s)\n",
                   removing ? "the device is going away" : "cancelled");
    }

    // Completion unlocks the pages, which also releases the system mapping (Learn, MmGetSystemAddressForMdlSafe); nothing
    // can reach the ring any more.
    WdfRequestComplete(Request, removing ? STATUS_DEVICE_REMOVED : STATUS_CANCELLED);

    ExReleaseRundownProtection(&control->Rundown);
}

//
// EvtFileCleanup's work: marks File cleaned up, so no ring is published on it from now on, and ends the attachment if File's
// request holds it (the handle closed with the ATTACH still pending). Rundown protection held by the caller.
//
static
VOID
NfVmic_DetachFile(
    _Inout_ PNF_APP_RING    Ring,
    _In_    WDFFILEOBJECT   File
)
{
    KIRQL           oldIrql;
    WDFREQUEST      request = NULL;
    WDFREQUEST      tapRequest = NULL;
    NTSTATUS        status = STATUS_SUCCESS;

    KeAcquireSpinLock(&Ring->Lock, &oldIrql);
    // In the same locked section as the detach: an ATTACH on File still on its way either was published before this (and is
    // ended below) or finds the flag and is refused.
    NfVmicGetFileContext(File)->CleanedUp = TRUE;
    PLOOPBACK_RING loop = Ring->Loopback;
    KeAcquireSpinLockAtDpcLevel(&loop->Lock);
    if (loop->Tap.File == File)
    {
        tapRequest = loop->Tap.Request;
        if (WdfRequestUnmarkCancelable(tapRequest) == STATUS_CANCELLED)
        {
            tapRequest = NULL; // the cancel callback completes the unpublished request
        }
        NfTapUnpublish(&loop->Tap);
    }
    KeReleaseSpinLockFromDpcLevel(&loop->Lock);
    if (Ring->Request != NULL && Ring->File == File)
    {
        request = Ring->Request;
        // Under the lock: the cancel routine takes it before it completes the request, so the request is still ours here
        // (Learn, WdfRequestUnmarkCancelable: never call it after EvtRequestCancel has completed the request).
        status = WdfRequestUnmarkCancelable(request);
        NfVmic_UnpublishLocked(Ring, NF_APP_DETACH_CLEANUP);
    }
    KeReleaseSpinLock(&Ring->Lock, oldIrql);

    if (tapRequest != NULL)
    {
        WdfRequestComplete(tapRequest, STATUS_CANCELLED);
    }
    if (request != NULL)
    {
        DbgPrintEx(DPFLTR_IHVAUDIO_ID, DPFLTR_INFO_LEVEL, "AudioCodec: app ring detached (handle closed)\n");

        // STATUS_CANCELLED: the cancel routine is on its way and completes the request (finding it unpublished).
        if (status != STATUS_CANCELLED)
        {
            WdfRequestComplete(request, STATUS_CANCELLED);
        }
    }
}

//
// Refused rundown protection (a handle closed on a control device whose cable has gone), it does nothing: the purge ended every
// request of the cable's first, and no ring can be published again.
//
_Use_decl_annotations_
static
VOID
NfVmic_EvtFileCleanup(
    WDFFILEOBJECT FileObject
)
{
    PNF_CONTROL_CONTEXT control = NfVmic_ControlOfFile(FileObject);

    if (control == NULL || !ExAcquireRundownProtection(&control->Rundown))
    {
        return;
    }

    NfVmic_DetachFile(&control->Cable->Ring, FileObject);

    ExReleaseRundownProtection(&control->Rundown);
}

static
VOID
NfVmic_CountReject(
    _Inout_ PNF_APP_RING    Ring,
    _In_    NTSTATUS        Status
)
{
    KIRQL oldIrql;

    KeAcquireSpinLock(&Ring->Lock, &oldIrql);
    if (Status == STATUS_DEVICE_BUSY)
    {
        Ring->Stats.BusyRejects++;
    }
    else if (Status == STATUS_NOT_SUPPORTED)
    {
        // NfVmic_Attach's one source of it: a capture stream open in another format.
        Ring->Stats.FormatRejects++;
    }
    else if (Status != STATUS_CANCELLED && Status != STATUS_DEVICE_REMOVED)
    {
        Ring->Stats.InvalidRejects++;
    }
    KeReleaseSpinLock(&Ring->Lock, oldIrql);
}

//
// The header's copy, checked. Everything the driver keeps comes from the copy: the app can change its memory meanwhile.
//
static
NTSTATUS
NfVmic_CheckHeader(
    _In_ const NF_VMIC_RING_HEADER* Header,
    _In_ ULONG                      BufferBytes,
    _In_ ULONG                      Version
)
{
    UINT32 capacity = Header->CapacityFrames;

    // Magic, then version, then everything else, so that another version's header gets STATUS_REVISION_MISMATCH whatever it
    // changed (the input's version, checked first, already tells a client of another version apart).
    if (Header->Magic != NF_VMIC_MAGIC)
    {
        return STATUS_INVALID_PARAMETER;
    }
    if (Header->Version != Version)
    {
        return STATUS_REVISION_MISMATCH;
    }
    if (Header->HeaderBytes != NF_VMIC_HEADER_BYTES)
    {
        return STATUS_INVALID_PARAMETER;
    }
    if (capacity < NF_VMIC_MIN_CAPACITY_FRAMES || capacity > NF_VMIC_MAX_CAPACITY_FRAMES || (capacity & (capacity - 1)) != 0)
    {
        return STATUS_INVALID_PARAMETER;
    }
    if (Header->SampleRate != NF_VMIC_SAMPLE_RATE ||
        Header->Channels != NF_VMIC_CHANNELS ||
        Header->SampleFormat != NF_VMIC_FORMAT_FLOAT32 ||
        Header->FrameBytes != NF_VMIC_FRAME_BYTES ||
        Header->Flags != 0)
    {
        return STATUS_INVALID_PARAMETER;
    }
    // 64-bit arithmetic, and the capacity is at most 2^18 here, so nothing can overflow.
    if (Header->TotalBytes != NF_VMIC_RING_BYTES(capacity) || NF_VMIC_RING_BYTES(capacity) != (UINT64)BufferBytes)
    {
        return STATUS_INVALID_BUFFER_SIZE;
    }

    return STATUS_SUCCESS;
}

//
// NF_VMIC_IOCTL_ATTACH: check, map, snapshot, publish under the lock, and leave the request pending. Rundown protection held by
// the caller (only until it returns: the pending request is the purge's to end).
//
static
VOID
NfVmic_Attach(
    _Inout_ PNF_CABLE   Cable,
    _In_    WDFREQUEST  Request,
    _In_    size_t      OutputBufferLength,
    _In_    size_t      InputBufferLength
)
{
    PNF_APP_RING            ring = &Cable->Ring;
    NTSTATUS                status;
    PNF_VMIC_ATTACH_IN      input = NULL;
    PMDL                    mdl = NULL;
    PUCHAR                  base;
    PNF_VMIC_RING_HEADER    header;
    NF_VMIC_RING_HEADER     copy;
    ULONG                   pid;
    WDFFILEOBJECT           file;
    KIRQL                   oldIrql;

    //
    // User mode only. The lifetime rules assume it (the I/O manager cancels a request when the thread or process that issued
    // it exits), and so does the probe that locked the pages in the caller's mode. low-latency-audio refuses other
    // requestors the same way (Device.cpp at dc76402, L2190).
    //
    if (WdfRequestGetRequestorMode(Request) != UserMode)
    {
        status = STATUS_INVALID_DEVICE_REQUEST;
        goto reject;
    }

    //
    // The input's magic and version before any size (nf_vmic.h): every version starts its input with those two fields, so a
    // client of another version gets STATUS_REVISION_MISMATCH whatever else it changed. Only the 8 bytes are read until the
    // length is known to be this version's.
    //
    if (InputBufferLength < RTL_SIZEOF_THROUGH_FIELD(NF_VMIC_ATTACH_IN, Version))
    {
        status = STATUS_INVALID_PARAMETER;
        goto reject;
    }
    status = WdfRequestRetrieveInputBuffer(Request, RTL_SIZEOF_THROUGH_FIELD(NF_VMIC_ATTACH_IN, Version), (PVOID*)&input, NULL);
    if (!NT_SUCCESS(status))
    {
        goto reject;
    }
    if (input->Magic != NF_VMIC_MAGIC)
    {
        status = STATUS_INVALID_PARAMETER;
        goto reject;
    }
    if (input->Version != NF_VMIC_VERSION && input->Version != NF_VMIC_LIVE_VERSION)
    {
        status = STATUS_REVISION_MISMATCH;
        goto reject;
    }
    // This version's input struct, exactly: the length first, then the fields past the first 8 bytes.
    if (InputBufferLength != sizeof(NF_VMIC_ATTACH_IN) || input->InBytes != sizeof(NF_VMIC_ATTACH_IN) ||
        input->Flags != (input->Version == NF_VMIC_LIVE_VERSION ? NF_VMIC_ATTACH_LIVE : 0u))
    {
        status = STATUS_INVALID_PARAMETER;
        goto reject;
    }

    //
    // The ring's length within the protocol's limits before anything maps or reads it. Before the header's version, which
    // can't be read without it; the input's version, checked above, is what tells another version apart.
    //
    if (OutputBufferLength < NF_VMIC_MIN_RING_BYTES || OutputBufferLength > NF_VMIC_MAX_RING_BYTES)
    {
        status = STATUS_INVALID_BUFFER_SIZE;
        goto reject;
    }

    //
    // METHOD_OUT_DIRECT: the output buffer is the IRP's MDL, its pages probed for write access and locked by the I/O manager
    // for the request's life (Learn, kernel/buffer-descriptions-for-i-o-control-codes). One MDL, exactly the buffer, from the
    // start of a page (the app VirtualAllocs it): the system mapping keeps the MDL's byte offset, so the header's fields are
    // naturally aligned there too.
    //
    status = WdfRequestRetrieveOutputWdmMdl(Request, &mdl);
    if (!NT_SUCCESS(status))
    {
        goto reject;
    }
    if (mdl->Next != NULL || MmGetMdlByteCount(mdl) != (ULONG)OutputBufferLength)
    {
        status = STATUS_INVALID_PARAMETER;
        goto reject;
    }
    if (MmGetMdlByteOffset(mdl) != 0)
    {
        status = STATUS_DATATYPE_MISALIGNMENT;
        goto reject;
    }

    //
    // Mapped into system space, no-execute (as low-latency-audio's AsioBufferObject.cpp at dc76402, L143). The mapping is
    // released when the request completes and the I/O manager unlocks the pages (Learn, MmGetSystemAddressForMdlSafe,
    // remarks): nothing here unmaps it, and nothing may touch it after the request completes.
    //
    base = (PUCHAR)MmGetSystemAddressForMdlSafe(mdl, NormalPagePriority | MdlMappingNoExecute);
    if (base == NULL)
    {
        status = STATUS_INSUFFICIENT_RESOURCES;
        goto reject;
    }
    header = (PNF_VMIC_RING_HEADER)base;

    // One copy of the header, checked; nothing from line 0 is read from the ring again.
    RtlCopyMemory(&copy, base, sizeof(copy));
    status = NfVmic_CheckHeader(&copy, (ULONG)OutputBufferLength, input->Version);
    if (!NT_SUCCESS(status))
    {
        goto reject;
    }

    pid = WdfRequestGetRequestorProcessId(Request);
    file = WdfRequestGetFileObject(Request);

    KeAcquireSpinLock(&ring->Lock, &oldIrql);

    if (ring->Removing)
    {
        status = STATUS_DEVICE_REMOVED;
        goto rejectLocked;
    }
    if (ring->Request != NULL)
    {
        status = STATUS_DEVICE_BUSY;
        goto rejectLocked;
    }

    //
    // A capture stream open in a format other than the ring's would hold the reader slot and get only zeros, so the conflict
    // shows here instead (nf_vmic.h). CaptureStreamOpen (StreamEngine.cpp) counts such a stream under this lock and refuses
    // one while a ring is published, which happens under this lock too: the check and the publish below are one step.
    //
    if (ring->OtherFormatCaptureOpens != 0)
    {
        status = STATUS_NOT_SUPPORTED;
        goto rejectLocked;
    }

    //
    // The handle's cleanup may have run already. IRP_MJ_CLEANUP comes when the last handle to the file object closes, even
    // while this request (which holds a reference to the file object, not a handle) is still on its way here, and KMDF then
    // calls NfVmic_EvtFileCleanup, which found nothing published; the framework's flush of the file's requests after it covers
    // only those still in its queues, never one the driver owns (WDF source: FxPkgGeneral::OnCleanup, FxIoQueue::
    // FlushByFileObject). Published now, the ring would stay attached with no handle left to cancel it through and no cleanup
    // to come: until the issuing thread exited (a handle on a completion port issues requests that belong to no thread, so
    // perhaps not even then) or the device went away, holding the app's pages locked and every other ATTACH at
    // STATUS_DEVICE_BUSY. NfVmic_DetachFile sets CleanedUp under this lock, so either it finds the request published and ends
    // it, or this finds the flag. (The cancel routine reaches the cable through the file too: a published request has one.)
    //
    if (file == NULL || NfVmicGetFileContext(file)->CleanedUp)
    {
        status = STATUS_CANCELLED;
        goto rejectLocked;
    }

    // Cancelable from here; WdfRequestMarkCancelableEx never calls the cancel routine itself, and the routine waits on the lock.
    status = WdfRequestMarkCancelableEx(Request, NfVmic_EvtRequestCancel);
    if (!NT_SUCCESS(status))
    {
        // STATUS_CANCELLED: cancelled already. Not published; ours to complete.
        goto rejectLocked;
    }

    ring->Request = Request;
    ring->File = file;
    ring->Header = header;
    ring->Data = base + NF_VMIC_HEADER_BYTES;
    ring->CapacityFrames = copy.CapacityFrames;
    ring->AttachPid = pid;
    ring->LiveFeed = (input->Flags & NF_VMIC_ATTACH_LIVE) != 0;
    ring->LiveStreams = 0;
    ring->ClockSequence = 0;
    ring->ReadFrame = 0;
    ring->LastWriteSeen = 0;
    ring->Reader = NULL;
    ring->ReaderState = 0;
    ring->ReaderPacketFrames = 0;
    ring->AttachResyncs = 0;
    ring->AttachMismatchPackets = 0;
    ring->AttachPasses = 0;
    ring->AttachFramesCopied = 0;
    ring->AttachUnderrunFrames = 0;
    ring->HistoryValid = FALSE;
    ring->HistoryLeadFrames = 0;
    ring->HistoryFrom = 0;
    ring->HistoryEnd = 0;
    ring->HistoryGapNext = 0;
    RtlZeroMemory(ring->HistoryGaps, sizeof(ring->HistoryGaps));
    // The skip log's records of the copy start again too (the last detach settled its claims).
    NfVmicAppRingSettleClaims(ring, TRUE);
    NfVmicAppRingMapReset(ring);
    ring->Stats.Attaches++;

    // The driver's line, zeroed, then ATTACHED: the app's sign, with ERROR_IO_PENDING, that the ring is live.
    RtlZeroMemory(base + NF_VMIC_DRIVER_LINE_OFFSET, NF_VMIC_LINE_BYTES);
    NfVmicStore32(&header->State, NF_VMIC_STATE_ATTACHED);

    KeReleaseSpinLock(&ring->Lock, oldIrql);

    DbgPrintEx(DPFLTR_IHVAUDIO_ID, DPFLTR_INFO_LEVEL, "AudioCodec: app ring attached (process %lu, %u frames)\n",
               pid, copy.CapacityFrames);

    // Pending until a detach completes it.
    return;

rejectLocked:
    KeReleaseSpinLock(&ring->Lock, oldIrql);

reject:
    NfVmic_CountReject(ring, status);
    WdfRequestComplete(Request, status);
}

//
// NF_VMIC_IOCTL_STATS: a snapshot of the cable's counters, in today's layout (NF_VMIC_STATS; D2 brings the per-cable layout).
// The output buffer is the system buffer (METHOD_BUFFERED), zeroed first so nothing of the kernel's leaks into it. Every counter
// is the binding's, from zero at its AddDevice.
//
static
VOID
NfVmic_Stats(
    _In_ PNF_CABLE  Cable,
    _In_ WDFREQUEST Request
)
{
    PNF_APP_RING    ring = &Cable->Ring;
    PNF_VMIC_STATS  out = NULL;
    NTSTATUS        status;
    LARGE_INTEGER   frequency;
    LARGE_INTEGER   now;
    KIRQL           oldIrql;

    status = WdfRequestRetrieveOutputBuffer(Request, sizeof(NF_VMIC_STATS), (PVOID*)&out, NULL);
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(Request, status);
        return;
    }

    RtlZeroMemory(out, sizeof(*out));
    (void)KeQueryPerformanceCounter(&frequency);
    out->Magic = NF_VMIC_MAGIC;
    out->Version = NF_VMIC_VERSION;
    out->StatsBytes = sizeof(NF_VMIC_STATS);
    out->QpcFrequency = (UINT64)frequency.QuadPart;
    out->SkipLogEntries = NF_VMIC_SKIP_LOG_ENTRIES;
    out->UnderrunLogEntries = NF_VMIC_UNDERRUN_LOG_ENTRIES;
    out->EventBytes = sizeof(NF_VMIC_EVENT);

    // The cable's timer statistics and capture-timestamp trace are interlocked: no lock.
    NfVmicCopyStreamStats(Cable, out->Stream);
    NfVmicCopyCaptureTrace(Cable, &out->CaptureTrace);

    KeAcquireSpinLock(&ring->Lock, &oldIrql);

    out->Ring = ring->Stats;
    out->SecondaryFramesCopied = ring->SecondaryFramesCopied;
    out->SecondaryUnderrunFrames = ring->SecondaryUnderrunFrames;
    out->ReaderHandoffs = ring->ReaderHandoffs;
    out->HandoffSkippedFrames = ring->HandoffSkippedFrames;
    out->SecondarySkips = ring->SecondarySkips;
    out->SecondarySkippedFrames = ring->SecondarySkippedFrames;
    // The copy's jumps, written under this lock as their entries are.
    out->SecondaryJumps = ring->SecondaryJumps;
    out->SecondaryJumpFrames = ring->SecondaryJumpFrames;
    if (ring->Header != NULL)
    {
        out->Flags |= NF_VMIC_STATS_ATTACHED;
        out->AttachedPid = ring->AttachPid;
        out->AttachedCapacityFrames = ring->CapacityFrames;
        out->AttachedReadFrame = ring->ReadFrame;
        out->AttachedWriteFrame = ring->LastWriteSeen;
        if (ring->Reader != NULL)
        {
            // What the stream holding the reader slot last wrote to the header (AppRingStoreCounters), so the two agree: READING
            // only if its latest pass read the ring, FORMAT_MISMATCH if it holds the slot in another format.
            if ((ring->ReaderState & NF_VMIC_STATE_READING) != 0)
            {
                out->Flags |= NF_VMIC_STATS_READING;
            }
            if ((ring->ReaderState & NF_VMIC_STATE_FORMAT_MISMATCH) != 0)
            {
                out->Flags |= NF_VMIC_STATS_FORMAT_MISMATCH;
            }
            out->ReaderPacketFrames = ring->ReaderPacketFrames;
        }
    }

    // The cable's own loopback ring, in the same context: always there while the control device is (Cable.h).
    if (ring->Loopback != NULL)
    {
        PLOOPBACK_RING loopback = ring->Loopback;

        // Lock order: the app ring's, then the loopback's (Cable.h).
        KeAcquireSpinLockAtDpcLevel(&loopback->Lock);
        out->Loopback.IdlePackets = loopback->IdlePackets;
        out->Loopback.MismatchPackets = loopback->MismatchPackets;
        out->Loopback.UnderrunPackets = loopback->UnderrunPackets;
        out->Loopback.UnderrunFrames = loopback->UnderrunFrames;
        out->Loopback.OverrunPackets = loopback->OverrunPackets;
        out->Loopback.CaptureAnchors = loopback->CaptureAnchors;
        out->Loopback.RenderRestarts = loopback->RenderRestarts;
        out->Loopback.RenderGapFills = loopback->RenderGapFills;
        out->Loopback.RenderLatePackets = loopback->RenderLatePackets;
        out->Loopback.RenderLostPackets = loopback->RenderLostPackets;
        out->Loopback.RenderNotOwner = loopback->RenderNotOwner;
        out->Loopback.RefusedOpens = loopback->RefusedOpens;
        out->LoopbackLeadSkips = loopback->LeadSkips;
        out->LoopbackLeadSkippedFrames = loopback->LeadSkippedFrames;
        //
        // The cable's event logs, inside both locks: every writer of them holds one or the other (the app ring's events the
        // app ring's, the loopback's its own), so the logs are copied at the instant the counters are, and agree with them.
        // Their own locks come last (Cable.h's order).
        //
        NfVmicCopyEventLog(&loopback->SkipLog, out->SkipLog, NF_VMIC_SKIP_LOG_ENTRIES, &out->SkipEventsLogged);
        NfVmicCopyEventLog(&loopback->UnderrunLog, out->UnderrunLog, NF_VMIC_UNDERRUN_LOG_ENTRIES, &out->UnderrunEventsLogged);
        KeReleaseSpinLockFromDpcLevel(&loopback->Lock);
        out->Flags |= NF_VMIC_STATS_LOOPBACK;
    }

    // The snapshot's time, read last: every counter and event-log entry it holds is from before it (an entry's Qpc is read as it
    // is logged), so nf-vmic-test's ages of the entries are never negative.
    now = KeQueryPerformanceCounter(NULL);
    out->QpcNow = (UINT64)now.QuadPart;

    KeReleaseSpinLock(&ring->Lock, oldIrql);

    WdfRequestCompleteWithInformation(Request, STATUS_SUCCESS, sizeof(NF_VMIC_STATS));
}

//
// Serve all panel readers from one per-cable snapshot for 10 ms. The timer never takes SnapshotLock.
static VOID NfVmic_Diagnostics(_In_ PNF_CONTROL_CONTEXT Control, _In_ WDFREQUEST Request)
{
    PVOID buffer;
    size_t capacity;
    NTSTATUS status = WdfRequestRetrieveOutputBuffer(Request, NF_VMIC_DIAGNOSTICS_V1_BYTES, &buffer, &capacity);
    if (!NT_SUCCESS(status))
    {
        WdfRequestComplete(Request, status);
        return;
    }
    ExAcquireFastMutex(&Control->SnapshotLock);
    const ULONGLONG now = KeQueryInterruptTime();
    NF_VMIC_DIAGNOSTICS* snapshot = &Control->Snapshot;
    if (snapshot->Version == 0 || now - Control->SnapshotAt >= 100000)
    {
        PNF_APP_RING ring = &Control->Cable->Ring;
        KIRQL oldIrql;
        NF_VMIC_STREAM_STATS streams[NF_VMIC_KINDS];
        NfVmicCopyStreamStats(Control->Cable, streams);
        snapshot->Version = NF_VMIC_DIAGNOSTICS_VERSION;
        snapshot->Bytes = sizeof(*snapshot);
        snapshot->TimerLateMaxUs = streams[NF_VMIC_KIND_CAPTURE].LatenessMaxHns / 10;
        KeAcquireSpinLock(&ring->Lock, &oldIrql);
        snapshot->Attached = ring->Header != NULL;
        snapshot->PacketFrames = ring->Header && ring->Reader ? ring->ReaderPacketFrames : 0;
        snapshot->UnderrunFrames = ring->Stats.UnderrunFrames + ring->SecondaryUnderrunFrames;
        snapshot->CaptureStreams = 0;
        snapshot->RenderLostPackets = 0;
        if (ring->Loopback)
        {
            KeAcquireSpinLockAtDpcLevel(&ring->Loopback->Lock);
            snapshot->UnderrunFrames += ring->Loopback->UnderrunFrames;
            snapshot->RenderLostPackets = ring->Loopback->RenderLostPackets;
            for (ULONG i = 0; i < LOOPBACK_OPEN_FORMATS; ++i)
                snapshot->CaptureStreams += ring->Loopback->CaptureOpen[i].Count;
            KeReleaseSpinLockFromDpcLevel(&ring->Loopback->Lock);
        }
        KeReleaseSpinLock(&ring->Lock, oldIrql);
        Control->SnapshotAt = now;
    }
    const size_t bytes = capacity >= sizeof(*snapshot) ? sizeof(*snapshot) : NF_VMIC_DIAGNOSTICS_V1_BYTES;
    RtlCopyMemory(buffer, snapshot, bytes);
    ExReleaseFastMutex(&Control->SnapshotLock);
    if (bytes == NF_VMIC_DIAGNOSTICS_V1_BYTES)
    {
        NF_VMIC_DIAGNOSTICS* reply = (NF_VMIC_DIAGNOSTICS*)buffer;
        reply->Version = 1;
        reply->Bytes = NF_VMIC_DIAGNOSTICS_V1_BYTES;
    }
    WdfRequestCompleteWithInformation(Request, STATUS_SUCCESS, bytes);
}

// The destination queue is specific to the cable binding selected at file creation.
//
_Use_decl_annotations_
static
VOID
NfVmic_EvtIoDeviceControl(
    WDFQUEUE    Queue,
    WDFREQUEST  Request,
    size_t      OutputBufferLength,
    size_t      InputBufferLength,
    ULONG       IoControlCode
)
{
    UNREFERENCED_PARAMETER(Queue);
    PNF_CONTROL_CONTEXT control = NfVmic_ControlOfFile(WdfRequestGetFileObject(Request));

    if (control == NULL || !ExAcquireRundownProtection(&control->Rundown))
    {
        WdfRequestComplete(Request, STATUS_INVALID_DEVICE_STATE);
        return;
    }

    switch (IoControlCode)
    {
    case NF_VMIC_IOCTL_TAP:
        NfVmic_Tap(control->Cable, Request, OutputBufferLength);
        break;
    case NF_VMIC_IOCTL_ATTACH:
        NfVmic_Attach(control->Cable, Request, OutputBufferLength, InputBufferLength);
        break;

    case NF_VMIC_IOCTL_STATS:
        // Windows checks the read and write access encoded in the IOCTL before dispatch.
        NfVmic_Stats(control->Cable, Request);
        break;

    case NF_VMIC_IOCTL_DIAGNOSTICS:
        NfVmic_Diagnostics(control, Request);
        break;

    default:
        WdfRequestComplete(Request, STATUS_INVALID_DEVICE_REQUEST);
        break;
    }

    ExReleaseRundownProtection(&control->Rundown);
}

// Two locks keep the last-PnP decision atomic without making an open wait for a queue purge or a control-device delete.
_Use_decl_annotations_
NTSTATUS NfVmic_InitializeControl(WDFDRIVER Driver)
{
    InitializeListHead(&g_Bindings);
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = Driver;
    NTSTATUS status = WdfWaitLockCreate(&attributes, &g_LifetimeLock);
    return NT_SUCCESS(status) ? WdfWaitLockCreate(&attributes, &g_DirectoryLock) : status;
}

// Count even an FDO whose cable feed cannot be started. Serializing the framework create itself closes the interval in
// which the previous last FDO's cleanup could otherwise delete the control device while the new FDO already exists.
_Use_decl_annotations_
NTSTATUS NfVmic_CreatePnpDevice(PWDFDEVICE_INIT* Init, PWDF_OBJECT_ATTRIBUTES Attributes, WDFDEVICE* Device)
{
    WdfWaitLockAcquire(g_LifetimeLock, NULL);
    NTSTATUS status = WdfDeviceCreate(Init, Attributes, Device);
    if (NT_SUCCESS(status))
    {
        ++g_PnpDevices;
        GetCodecDeviceContext(*Device)->Cable.PnpCounted = TRUE;
    }
    WdfWaitLockRelease(g_LifetimeLock);
    return status;
}

// LifetimeLock held. Keep even a partially initialized CDO until the last PnP cleanup. If creating the default queue
// failed, another cable can retry on the same, still-unpublished CDO. There is no public link to a partially built queue.
static NTSTATUS NfVmic_EnsureControlDevice(WDFDRIVER Driver)
{
    if (g_ControlDevice == NULL)
    {
        NTSTATUS status = RtlStringCchPrintfW(g_ControlName, ARRAYSIZE(g_ControlName), L"\\Device\\AcxLlCableControl_%I64u", ++g_ControlEpoch);
        if (!NT_SUCCESS(status)) return status;
        PWDFDEVICE_INIT init = WdfControlDeviceInitAllocate(Driver, &g_NfVmicSddl);
        if (init == NULL) return STATUS_INSUFFICIENT_RESOURCES;
        auto releaseInit = scope_exit([&init]() { if (init != NULL) WdfDeviceInitFree(init); });
        // The namespace gets the same kernel-enforced ACL as the device. Only administrators and SYSTEM have write access.
        WdfDeviceInitSetCharacteristics(init, FILE_DEVICE_SECURE_OPEN, FALSE);
        WdfDeviceInitSetExclusive(init, FALSE);
        UNICODE_STRING name;
        RtlInitUnicodeString(&name, g_ControlName);
        status = WdfDeviceInitAssignName(init, &name);
        if (!NT_SUCCESS(status)) return status;
        WDF_FILEOBJECT_CONFIG fileConfig;
        WDF_FILEOBJECT_CONFIG_INIT(&fileConfig, NfVmic_EvtFileCreate, WDF_NO_EVENT_CALLBACK, NfVmic_EvtFileCleanup);
        WDF_OBJECT_ATTRIBUTES fileAttributes;
        WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&fileAttributes, NF_VMIC_FILE_CONTEXT);
        fileAttributes.EvtDestroyCallback = NfVmic_EvtFileDestroy;
        fileAttributes.ExecutionLevel = WdfExecutionLevelPassive;
        fileAttributes.SynchronizationScope = WdfSynchronizationScopeNone;
        WdfDeviceInitSetFileObjectConfig(init, &fileConfig, &fileAttributes);
        WdfDeviceInitSetIoInCallerContextCallback(init, NfVmic_InCallerContext);
        status = WdfDeviceCreate(&init, WDF_NO_OBJECT_ATTRIBUTES, &g_ControlDevice);
        if (!NT_SUCCESS(status)) return status;
    }
    if (g_DispatchQueue == NULL)
    {
        WDF_IO_QUEUE_CONFIG config;
        WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&config, WdfIoQueueDispatchParallel);
        config.PowerManaged = WdfFalse;
        config.EvtIoDeviceControl = NfVmic_RouteRequest;
        WDF_OBJECT_ATTRIBUTES attributes;
        WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
        attributes.ExecutionLevel = WdfExecutionLevelPassive;
        NTSTATUS status = WdfIoQueueCreate(g_ControlDevice, &config, &attributes, &g_DispatchQueue);
        if (!NT_SUCCESS(status)) return status;
        WdfControlFinishInitializing(g_ControlDevice);
    }
    return STATUS_SUCCESS;
}

// LifetimeLock held. Openers cannot see the directory entry until both names and the cable's queue exist.
static NTSTATUS NfVmic_PublishCable(WDFDRIVER Driver, PNF_CABLE Cable)
{
    NTSTATUS status = NfVmic_EnsureControlDevice(Driver);
    if (!NT_SUCCESS(status)) return status;
    PNF_CONTROL_CONTEXT binding = (PNF_CONTROL_CONTEXT)ExAllocatePool2(POOL_FLAG_NON_PAGED, sizeof(NF_CONTROL_CONTEXT), DeviceDriverTag);
    if (binding == NULL) return STATUS_INSUFFICIENT_RESOURCES;
    binding->References = 1; // the binding's own reference, from AddDevice to PnP cleanup
    binding->Device = g_ControlDevice;
    binding->Cable = Cable;
    ExInitializeRundownProtection(&binding->Rundown);
    ExInitializeFastMutex(&binding->SnapshotLock);
    auto releaseBinding = scope_exit([binding]() { NfVmic_ReleaseBinding(binding); });

    WDF_IO_QUEUE_CONFIG config;
    WDF_IO_QUEUE_CONFIG_INIT(&config, WdfIoQueueDispatchParallel);
    config.PowerManaged = WdfFalse;
    config.EvtIoDeviceControl = NfVmic_EvtIoDeviceControl;
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ExecutionLevel = WdfExecutionLevelPassive;
    status = WdfIoQueueCreate(g_ControlDevice, &config, &attributes, &binding->Queue);
    if (!NT_SUCCESS(status)) return status;
    auto releaseQueue = scope_exit([binding]() { WdfObjectDelete(binding->Queue); });

    WCHAR targetText[ARRAYSIZE(g_ControlName) + NF_CABLE_ID_CHARS + 1];
    status = RtlStringCchPrintfW(targetText, ARRAYSIZE(targetText), L"%ws\\%ws", g_ControlName, Cable->IdText);
    if (!NT_SUCCESS(status)) return status;
    UNICODE_STRING target, ntName, dosName;
    RtlInitUnicodeString(&target, targetText);
    RtlInitUnicodeString(&ntName, Cable->DeviceName);
    RtlInitUnicodeString(&dosName, Cable->LinkName);
    WdfWaitLockAcquire(g_DirectoryLock, NULL);
    auto releaseDirectory = scope_exit([]() { WdfWaitLockRelease(g_DirectoryLock); });
    status = IoCreateSymbolicLink(&ntName, &target);
    if (!NT_SUCCESS(status)) return status;
    status = IoCreateSymbolicLink(&dosName, &ntName);
    if (!NT_SUCCESS(status))
    {
        (void)IoDeleteSymbolicLink(&ntName);
        return status;
    }
    Cable->Control = binding;
    InsertTailList(&g_Bindings, &binding->Entry);
    releaseQueue.release();
    releaseBinding.release();
    return STATUS_SUCCESS;
}

_Use_decl_annotations_
NTSTATUS NfVmic_CableAdd(WDFDRIVER Driver, PNF_CABLE Cable)
{
    WdfWaitLockAcquire(g_LifetimeLock, NULL);
    NTSTATUS status = NfVmic_PublishCable(Driver, Cable);
    WdfWaitLockRelease(g_LifetimeLock);
    Cable->ControlStatus = status;
    if (!NT_SUCCESS(status))
    {
        DbgPrintEx(DPFLTR_IHVAUDIO_ID, DPFLTR_WARNING_LEVEL, "AudioCodec: cable %ws has no app feed (0x%08X)\n", Cable->Label, status);
    }
    return status;
}

_Use_decl_annotations_
VOID NfVmic_CableCleanup(PNF_CABLE Cable)
{
    PNF_CONTROL_CONTEXT binding = Cable->Control;
    if (binding == NULL) return;
    KIRQL oldIrql;
    KeAcquireSpinLock(&Cable->Ring.Lock, &oldIrql);
    Cable->Ring.Removing = TRUE;
    KeReleaseSpinLock(&Cable->Ring.Lock, oldIrql);

    WdfWaitLockAcquire(g_DirectoryLock, NULL);
    RemoveEntryList(&binding->Entry);
    UNICODE_STRING name;
    RtlInitUnicodeString(&name, Cable->LinkName);
    (void)IoDeleteSymbolicLink(&name);
    RtlInitUnicodeString(&name, Cable->DeviceName);
    (void)IoDeleteSymbolicLink(&name);
    WdfWaitLockRelease(g_DirectoryLock);

    // The purge cancels pending ATTACH/TAP and waits for their completions. Its stopped queue rejects forwards on old
    // files. The rundown then joins forwards, cancel routines and file cleanup before the queue or cable memory goes.
    WdfIoQueuePurgeSynchronously(binding->Queue);
    ExWaitForRundownProtectionRelease(&binding->Rundown);
    WdfObjectDelete(binding->Queue);
    binding->Cable = NULL;
    Cable->Control = NULL;
    NfVmic_ReleaseBinding(binding);
}

_Use_decl_annotations_
VOID NfVmic_PnpCleanup(PNF_CABLE Cable)
{
    // WdfDeviceCreate can dispose a partially configured FDO before returning an error while its caller still holds
    // LifetimeLock. A zero-initialized FDO has neither acquired a count nor published any control state.
    if (!Cable->PnpCounted) return;
    WdfWaitLockAcquire(g_LifetimeLock, NULL);
    Cable->PnpCounted = FALSE;
    NT_ASSERT(g_PnpDevices != 0);
    if (--g_PnpDevices == 0 && g_ControlDevice != NULL)
    {
        // All cable queues and aliases are already retired. Old files may hold this epoch's device open while a new
        // first PnP device creates the next epoch. Neither its name nor an existing file binding is reused.
        WdfObjectDelete(g_ControlDevice);
        g_ControlDevice = NULL;
        g_DispatchQueue = NULL;
    }
    WdfWaitLockRelease(g_LifetimeLock);
}
