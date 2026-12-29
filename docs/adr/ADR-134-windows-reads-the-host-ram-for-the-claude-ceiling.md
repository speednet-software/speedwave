# ADR-134: Windows reads the host RAM for the Claude ceiling

> **Status:** Proposed
> **Date:** 2026-12-29
> **Context:** ADR-091 sizes the `claude` container's memory ceiling from the VM size, and the VM size from the host RAM. On macOS the runtime reads the host RAM (`sysctl hw.memsize`). On Windows it had no probe, so `host_total_memory_gib` fell back to a fixed 16 GiB, an 8 GiB VM estimate and the 6 GiB base ceiling, whatever the machine had. ADR-091 kept that on purpose until a measurement justified a real probe. System Health now reports the host RAM, and the Windows reading it needs is the same number the sizing uses, so one reading serves both. This ADR supersedes the Windows decision of ADR-091 only (decision 2, the Windows bullet, and the consequence that Windows stays at 6 GiB); the formula, its constants and the macOS behaviour stand unchanged.

## Decision

### 1. Windows reads the installed host RAM

`host_memory::host_total_bytes` is the one host RAM reading on both platforms. On Windows it calls `GetPhysicallyInstalledSystemMemory` (kilobytes of installed RAM)[^1] and falls back to the `ullTotalPhys` of `GlobalMemoryStatusEx`[^2] when that call fails. `resources.rs::host_total_memory_gib` takes it, and keeps the 16 GiB fallback only for the case where both calls fail.

The installed figure is the primary one because `ullTotalPhys` is the memory the operating system can use, which is below the installed amount on a host with reserved firmware or integrated graphics memory: a 16 GB host would read as 15 GiB and trip the "at least 16 GiB" warning of the system check. When only the fallback answers, the figure is floored to whole GiB and such a host can still read one GiB low.

### 2. The reading sizes the VM estimate and the Claude ceiling on Windows

`resolved_vm_memory_gib()` is unchanged: `desired_vm_memory_gib(host_total_memory_gib())`. On Windows it now yields half the host RAM, the default size of a WSL2 VM[^3], instead of the fixed 8 GiB. Through `claude_memory_gib` a host of 32 GiB or more gets a 12 GiB Claude ceiling, a 16 GiB host keeps 6 GiB, and a host that cannot be read keeps 6 GiB.

WSL2 memory is still unmanaged: Speedwave does not write `.wslconfig`. A person whose `.wslconfig` gives the VM less than half the host RAM gets a ceiling above what the VM can hold. Limits are ceilings, not reservations (ADR-068 decision 2), so nothing is over-committed, but a container that reaches memory the VM does not have is killed (the exit-137 class of ADR-068). ADR-091 avoided that case by leaving Windows at 6 GiB; this ADR accepts it, because the same reading is already shown to the person in System Health.

## Consequences

- Windows hosts with 32 GiB or more get the same 12 GiB ceiling as macOS hosts of that size, and three concurrent chat tabs fit.
- A Windows host with a custom `.wslconfig` below half the host RAM can see the container killed at its ceiling. Nothing detects the configured WSL2 size.
- The Windows 16 GiB fallback of `resources.rs` still exists, for a failed reading.
- The phase 5 measurement of real multi-tab footprints named in ADR-091 still decides whether the per-tab constant, the headroom or the cap change.

## References

- ADR-091: tab-aware Claude memory ceiling (its Windows decision is superseded here)
- ADR-068: resource budget SSOT (decision 4, VM sizing, unchanged)
- ADR-130: stacks in the VM and System Health

[^1]: `GetPhysicallyInstalledSystemMemory`: retrieves the amount of RAM physically installed on the computer, in kilobytes. <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getphysicallyinstalledsystemmemory>

[^2]: `GlobalMemoryStatusEx`: `ullTotalPhys` is the amount of actual physical memory, in bytes. <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/ns-sysinfoapi-memorystatusex>

[^3]: WSL2 `.wslconfig`: the `memory` setting defaults to "50% of total memory on Windows". <https://learn.microsoft.com/en-us/windows/wsl/wsl-config>
