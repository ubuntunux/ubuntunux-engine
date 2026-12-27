use ash::vk;
use core_schema::GpuPassTimingReport;

/// Computes the valid tick bitmask matching `RustEngine3D/src/vulkan_context/gpu_profiler.rs`.
pub fn compute_timestamp_mask(valid_bits: u32) -> u64 {
    if valid_bits == 0 {
        0
    } else if valid_bits >= 64 {
        u64::MAX
    } else {
        (1u64 << valid_bits) - 1
    }
}

/// Converts raw Vulkan timestamp deltas into milliseconds.
pub fn timestamp_ticks_to_ms(
    start_ticks: u64,
    end_ticks: u64,
    tick_mask: u64,
    timestamp_period_ns: f64,
) -> f64 {
    if tick_mask == 0 || timestamp_period_ns <= 0.0 {
        return 0.0;
    }
    let delta_ticks = end_ticks.wrapping_sub(start_ticks) & tick_mask;
    (delta_ticks as f64) * timestamp_period_ns * 1e-6
}

/// Lightweight Vulkan 1.3 `Synchronization2` GPU timestamp profiler.
pub struct VkGpuProfiler {
    query_pool: vk::QueryPool,
    query_capacity: u32,
    timestamp_period_ns: f64,
    timestamp_mask: u64,
    supported: bool,
    recorded_passes: Vec<(&'static str, u32, u32)>,
    next_query: u32,
}

impl VkGpuProfiler {
    #[allow(unsafe_code)]
    pub fn new(
        device: &ash::Device,
        timestamp_period_ns: f64,
        timestamp_valid_bits: u32,
        max_passes: u32,
    ) -> Self {
        let timestamp_mask = compute_timestamp_mask(timestamp_valid_bits);
        let supported = timestamp_period_ns > 0.0 && timestamp_mask != 0 && max_passes > 0;
        let query_capacity = max_passes * 2;
        let query_pool = if supported {
            let info = vk::QueryPoolCreateInfo::default()
                .query_type(vk::QueryType::TIMESTAMP)
                .query_count(query_capacity);
            // SAFETY: Valid logical device.
            unsafe { device.create_query_pool(&info, None) }.unwrap_or(vk::QueryPool::null())
        } else {
            vk::QueryPool::null()
        };
        Self {
            query_pool,
            query_capacity,
            timestamp_period_ns,
            timestamp_mask,
            supported: supported && query_pool != vk::QueryPool::null(),
            recorded_passes: Vec::with_capacity(max_passes as usize),
            next_query: 0,
        }
    }

    #[allow(dead_code)]
    pub fn is_supported(&self) -> bool {
        self.supported
    }

    #[allow(unsafe_code)]
    pub fn reset_for_frame(&mut self, device: &ash::Device, cmd: vk::CommandBuffer) {
        self.recorded_passes.clear();
        self.next_query = 0;
        if self.supported {
            // SAFETY: `cmd` is recording outside a render pass instance.
            unsafe { device.cmd_reset_query_pool(cmd, self.query_pool, 0, self.query_capacity) };
        }
    }

    #[allow(unsafe_code)]
    pub fn begin_pass(
        &mut self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        name: &'static str,
    ) -> Option<usize> {
        if !self.supported || self.next_query + 2 > self.query_capacity {
            return None;
        }
        let begin_q = self.next_query;
        let end_q = self.next_query + 1;
        self.next_query += 2;
        // SAFETY: Valid query index reset earlier in this command buffer.
        unsafe {
            device.cmd_write_timestamp2(
                cmd,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                self.query_pool,
                begin_q,
            );
        }
        let idx = self.recorded_passes.len();
        self.recorded_passes.push((name, begin_q, end_q));
        Some(idx)
    }

    #[allow(unsafe_code)]
    pub fn end_pass(&self, device: &ash::Device, cmd: vk::CommandBuffer, handle: Option<usize>) {
        if !self.supported {
            return;
        }
        let Some(idx) = handle else {
            return;
        };
        if let Some(&(_, _, end_q)) = self.recorded_passes.get(idx) {
            // SAFETY: Valid query index reset earlier in this command buffer.
            unsafe {
                device.cmd_write_timestamp2(
                    cmd,
                    vk::PipelineStageFlags2::BOTTOM_OF_PIPE,
                    self.query_pool,
                    end_q,
                );
            }
        }
    }

    /// Reads completed timestamps after the submitting fence has signaled.
    #[allow(unsafe_code)]
    pub fn resolve(&self, device: &ash::Device) -> (f64, Vec<GpuPassTimingReport>) {
        if !self.supported || self.next_query == 0 {
            return (0.0, Vec::new());
        }
        let mut raw = vec![0u64; self.next_query as usize];
        // SAFETY: Called strictly after fence wait guarantees query availability.
        let ok = unsafe {
            device.get_query_pool_results(
                self.query_pool,
                0,
                &mut raw,
                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
            )
        };
        if ok.is_err() {
            return (0.0, Vec::new());
        }

        let mut total_ms = 0.0;
        let mut passes = Vec::with_capacity(self.recorded_passes.len());
        for &(name, begin_q, end_q) in &self.recorded_passes {
            let ms = timestamp_ticks_to_ms(
                raw[begin_q as usize],
                raw[end_q as usize],
                self.timestamp_mask,
                self.timestamp_period_ns,
            );
            total_ms += ms;
            passes.push(GpuPassTimingReport {
                name: name.to_owned(),
                gpu_ms: ms,
            });
        }
        (total_ms, passes)
    }

    #[allow(unsafe_code)]
    pub fn destroy(&mut self, device: &ash::Device) {
        if self.query_pool != vk::QueryPool::null() {
            // SAFETY: Device is idle before destruction.
            unsafe { device.destroy_query_pool(self.query_pool, None) };
            self.query_pool = vk::QueryPool::null();
        }
        self.supported = false;
    }
}
