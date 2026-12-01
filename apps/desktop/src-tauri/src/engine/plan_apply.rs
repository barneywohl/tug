//! Apply a `RunPlan` to llama.cpp model/context params (bundled llama-cpp-2).

use super::run_plan::RunPlan;
use llama_cpp_2::model::params::LlamaModelParams;
use std::pin::Pin;

pub fn base_model_params(plan: &RunPlan, shared_fit: bool) -> LlamaModelParams {
    let mut params = LlamaModelParams::default()
        .with_use_mmap(plan.mmap)
        .with_use_mlock(false);
    // The native fitter requires the untouched automatic layer sentinel.
    // Local loads keep the existing explicit layer plan.
    if !shared_fit { params = params.with_n_gpu_layers(plan.n_gpu_layers); }
    if plan.experts_on_cpu {
        Pin::new(&mut params).add_cpu_moe_override();
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_fitter_gets_automatic_layers_while_local_load_keeps_its_plan() {
        let plan = super::super::run_plan::legacy_plan(true);
        assert_eq!(base_model_params(&plan, true).n_gpu_layers(), -1);
        assert_eq!(base_model_params(&plan, false).n_gpu_layers(), 999);
        let cpu = super::super::run_plan::legacy_plan(false);
        assert_eq!(base_model_params(&cpu, false).n_gpu_layers(), 0);
    }
}
