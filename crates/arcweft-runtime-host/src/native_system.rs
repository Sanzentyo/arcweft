pub use arcweft_host_adapter::HostSystemInfo;

pub fn host_system_info() -> HostSystemInfo {
    HostSystemInfo {
        physical_cores: num_cpus::get_physical().max(1),
        logical_threads: num_cpus::get().max(1),
        available_parallelism: std::thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get),
    }
}
