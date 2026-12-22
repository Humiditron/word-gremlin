To get maximum throughput out of sub-3B models in llama.cpp, focus on eliminating batching overhead, keeping the entire model plus KV cache in VRAM/unified memory, and preventing excessive reasoning token loops. [1] (/goto?url=CAESmgEBxCJF1zR_9RqChlSbiLv2k3gej80Z_1KXbxZzTpePi1Uuyr-P3wJnGPA8HaUMrTGM9g-0cUb88mh0rNl1xd2kEr79OjVOU_ZZ_nt5fKMWz7q4EiNyCq6NelSFGfl1viTRW_bLlGMtc6pB_rtJrrb72r8N-zauEeTkA6BHO7QmsIbv-mPR0uC10Cx-HSdTwJL5A8d45xVWk3hR), [2] (/goto?url=CAESegHEIkXXPBUY48Rtu62sjwaN-UvLxWaDv4rBbMs2mJNtpv9HvusbhJaO5qD0xlCpxleYWsuVmv66WZZ-GyvI-KeCTezKTZKrLRzkNRPtkdSacj92298s9KOH-9_-_Jw96DUSf7m1z1B75sXK4avoR4x5aurMTrU2m1UL), [3] (/goto?url=CAESXwHEIkXXGcIzXZHUHSwkxXEqzijJCTNcl7GOAxEnZXIuVeps-rImFuG8SQlD9eez82pma3AIxqspLorc_0J30_kuFQfToRtMs5VO1odvmMJT5oYAVhIhPh3t444U3Y0B)

Universal Baseline Flags (All 4 Models)

Use these flags across all four models for single-user, low-latency serving:
bash
llama-server -m <model.gguf> \
  -ngl 99 \
  -fa on \
  -c 8192 \
  -np 1 \
  -b 2048 -ub 512 \
  --jinja \
  --no-warmup
Use code with caution.
• -np 1 (Parallel Slots). Small models process tokens so fast that default multi-slot KV allocation wastes memory and degrades cache reuse. Always lock to 1 for local single-user workloads. [1] (/goto?url=CAESXwHEIkXXGcIzXZHUHSwkxXEqzijJCTNcl7GOAxEnZXIuVeps-rImFuG8SQlD9eez82pma3AIxqspLorc_0J30_kuFQfToRtMs5VO1odvmMJT5oYAVhIhPh3t444U3Y0B)
• -b 2048 -ub 512 (Batch & Micro-Batch). Maximizes prefill (prompt ingestion) speed on GPUs and Apple Silicon. (Note: If running CPU-only, drop -ub to 128 or 256 to match CPU cache lines.) [1] (/goto?url=CAESpAEBxCJF13H2KjSxTc5Kzb8Zq_cifjaNESVGZzqA7XSLMlmz1yRRAFf4YE_jCd_3koUKYOCR0OI2vGuUNLQTGEjHZixUxV1ywjJFREwwKnMQ1Zx7qjk6P7rxaTjmH_6_ZWO1ZqHKs-g0bATSgQpJeL4jvseAkQ4NG_IMCsnxW5E8EUgFNC7DKKi-2OHWSpVWyZVJqVUFJLuOhFCIodF5iLMi9Qzx0A), [2] (/goto?url=CAESZwHEIkXXdMLH84WyDiYyiwT9SiXJ8zQujDYwg41R2z46Kq1HjVZyW8jnintp0bFbGdK7VSvxRvkWyD-v39bEH_4cC8EwTAFE2opsOw8DrCUjDRXIVGgIe14Ek4hmrItC59ptT63n6RE), [3] (/goto?url=CAESegHEIkXXPBUY48Rtu62sjwaN-UvLxWaDv4rBbMs2mJNtpv9HvusbhJaO5qD0xlCpxleYWsuVmv66WZZ-GyvI-KeCTezKTZKrLRzkNRPtkdSacj92298s9KOH-9_-_Jw96DUSf7m1z1B75sXK4avoR4x5aurMTrU2m1UL)
• -fa on (Flash Attention). Cuts KV cache memory footprint and speeds up attention on long prompts. (If you are on an older Intel iGPU or older Vulkan driver where Flash Attention slows down prefill, switch to -fa off.) [1] (/goto?url=CAESogEBxCJF1-66xizhrNpBmFKbiTzzh2acOrMuy8V3LSLgreqf7KcQwy6TSri-BUhWzTLky5XcyxbJerghRs8VCUvRmYfIIKpGLTwo7DGJY_UcL65VNHGnl_J3lI-9UQSIgIaXApQ92mk7FdouZ6VO6b0JoQxlTNH2OskMVAb0AnHNjuOA8y_Apr0uTygS2f53kRan8j0DBHHj6KC4CZydQFGZYXU), [2] (/goto?url=CAESegHEIkXXPBUY48Rtu62sjwaN-UvLxWaDv4rBbMs2mJNtpv9HvusbhJaO5qD0xlCpxleYWsuVmv66WZZ-GyvI-KeCTezKTZKrLRzkNRPtkdSacj92298s9KOH-9_-_Jw96DUSf7m1z1B75sXK4avoR4x5aurMTrU2m1UL), [3] (/goto?url=CAESXwHEIkXXGcIzXZHUHSwkxXEqzijJCTNcl7GOAxEnZXIuVeps-rImFuG8SQlD9eez82pma3AIxqspLorc_0J30_kuFQfToRtMs5VO1odvmMJT5oYAVhIhPh3t444U3Y0B)
• --no-warmup. Skips the dummy inference pass at startup so tiny models boot almost instantaneously. [1] (/goto?url=CAESbwHEIkXXDP5yrUTJPUpBzA91osEiKsgEXuO2FoUVfn8U0HhC3q2DuGos4u-_DAzRX86Vc_KDkjv2mld1ppF2Kae5P3FZqTUoYi8LurpJfcjrNNv7JJLuutgQSY3I3OSRy4g7z0VLfBofiPn7mDztEg), [2] (/goto?url=CAESeAHEIkXXRU930MFZXAC5C7wDlV0kv9rGYvoPCy9UHIRfG5CkWbecKkvEAovZrzdp_SnWwb2UFbeLrNq6mfXl8abD7_Sj_U5tKrip8eXWrlGf2xxg9K37u-4eqBoe6CZiHP-skEcvh0IyaUEfdpD6uqD9AAVwFbbmEw)
• KV Cache Quantization (-ctk q8_0 -ctv q8_0). Because these models are already small (~1–2.5 GB), leave the KV cache at default f16 for contexts under 16K to preserve maximum accuracy. Only add -ctk q8_0 -ctv q8_0 if you push context to 32768+ on tight VRAM. [1] (/goto?url=CAESZwHEIkXXdMLH84WyDiYyiwT9SiXJ8zQujDYwg41R2z46Kq1HjVZyW8jnintp0bFbGdK7VSvxRvkWyD-v39bEH_4cC8EwTAFE2opsOw8DrCUjDRXIVGgIe14Ek4hmrItC59ptT63n6RE), [2] (/goto?url=CAESXwHEIkXXGcIzXZHUHSwkxXEqzijJCTNcl7GOAxEnZXIuVeps-rImFuG8SQlD9eez82pma3AIxqspLorc_0J30_kuFQfToRtMs5VO1odvmMJT5oYAVhIhPh3t444U3Y0B)

Model-Specific Optimizations & Sampling

Each of these four architectures has distinct quirks around reasoning tokens, Per-Layer Embeddings (PLE), and sampling penalties: [1] (/goto?url=CAESigEBxCJF19InVboH0MndojX_hVl14USSPtpl1eV85empADSaWC8JKN20ANeG2Z5XAZe3t1Y_sw60HdqCGyqfHhG5L77YuYcdl0KliozcNaj9-JezWOZLNHlOzI7ED-onWC4OwLvNIfqMD2ZYK8O2FKF7TnImANNIMlhtVIjx2Qb9fMUtEyx5_LdIvRY), [2] (/goto?url=CAESmgEBxCJF1zR_9RqChlSbiLv2k3gej80Z_1KXbxZzTpePi1Uuyr-P3wJnGPA8HaUMrTGM9g-0cUb88mh0rNl1xd2kEr79OjVOU_ZZ_nt5fKMWz7q4EiNyCq6NelSFGfl1viTRW_bLlGMtc6pB_rtJrrb72r8N-zauEeTkA6BHO7QmsIbv-mPR0uC10Cx-HSdTwJL5A8d45xVWk3hR), [3] (/goto?url=CAESegHEIkXXPBUY48Rtu62sjwaN-UvLxWaDv4rBbMs2mJNtpv9HvusbhJaO5qD0xlCpxleYWsuVmv66WZZ-GyvI-KeCTezKTZKrLRzkNRPtkdSacj92298s9KOH-9_-_Jw96DUSf7m1z1B75sXK4avoR4x5aurMTrU2m1UL)

Model	Specific Optimization Flags	Recommended Sampling	Key Bottleneck / Watchout
gemma-4-E2B-it-Q4_K_M
	Keep default --mmap enabled; optional speculative decoding with Gemma 4 E2B assistant (-md) for code/structured output	--temp 1.0 --top-k 64 --top-p 0.95 --repeat-penalty 1.0	Per-Layer Embeddings (PLE): Do not use --no-mmap on low-RAM devices, as E2B streams PLE weights efficiently via mmap. Also avoid high repetition/presence penalties, which degrade Gemma 4 output.
granite-4.2-3b-Q4_K_M
	--jinja (mandatory for <think> tag extraction)	--temp 0.6 --top-p 0.95 (reasoning) or --temp 0.0 (tool calls)	Reasoning Overhead: Granite 4.2 defaults to emitting <think> blocks. For fast API/tool calls, disable thinking in your system prompt or chat template kwargs to cut latency by 3x–5x.
LFM3-1.7B-QAD-Q4_0
	Requires llama.cpp b11960+; add --chat-template-kwargs '{"enable_thinking":false}' when speed matters	--temp 0.1 --top-k 50 --repeat-penalty 1.1	Decode vs. Prefill: Liquid's hybrid architecture prefills extremely fast, so total response time is dominated by generated reasoning length. Disabling thinking mode cuts short-query latency from seconds to milliseconds.
Qwen2.5-1.5B-Instruct-Q4_K_M
	--jinja (for native ChatML & tool-call parsing)	--temp 0.7 --top-p 0.8 --top-k 20 --repeat-penalty 1.05	Repetition Loops: At 1.5B parameters in Q4_K_M, Qwen2.5 can loop on long generations without a slight --repeat-penalty (1.05–1.1).


Hardware-Specific Tweaks

• CPU-Only / Edge / Raspberry Pi: Replace -ngl 99 with -ngl 0, set -t <physical_cores> (never logical hyperthreads), and add --poll 50 (or 100 on dedicated edge devices) to reduce thread wake-up latency between token steps.
• NVIDIA / AMD / Apple Silicon GPU: Ensure all layers offload (offloaded X/X layers to GPU in startup logs). If you are running automated tool calls or coding autocomplete, consider upgrading Qwen2.5-1.5B and Granite-4.2-3B from Q4_K_M to Q8_0—at ~1.6 GB to ~3.2 GB, Q8_0 fits easily in almost any VRAM buffer and runs at nearly identical memory-bandwidth speeds while noticeably improving instruction following. [1] (/goto?url=CAESZwHEIkXXdMLH84WyDiYyiwT9SiXJ8zQujDYwg41R2z46Kq1HjVZyW8jnintp0bFbGdK7VSvxRvkWyD-v39bEH_4cC8EwTAFE2opsOw8DrCUjDRXIVGgIe14Ek4hmrItC59ptT63n6RE), [2] (/goto?url=CAESpAEBxCJF13H2KjSxTc5Kzb8Zq_cifjaNESVGZzqA7XSLMlmz1yRRAFf4YE_jCd_3koUKYOCR0OI2vGuUNLQTGEjHZixUxV1ywjJFREwwKnMQ1Zx7qjk6P7rxaTjmH_6_ZWO1ZqHKs-g0bATSgQpJeL4jvseAkQ4NG_IMCsnxW5E8EUgFNC7DKKi-2OHWSpVWyZVJqVUFJLuOhFCIodF5iLMi9Qzx0A), [3] (/goto?url=CAEShwEBxCJF1wtwso5VXbHKSUGYFa-zH5TkeokMY-2_nB2p0ZYl5TNLRqOAbUgr80u0yAOi2UvkSMdobp_A3ILpR55W9zVXPDez0ncrUw6DsStxdadtcFgGsFZ-O4IFfA0P0vRECkjd0S-C6BPY-WCS3sFOCbDCtkh2Kvp1QNlvEa2_8GWiUW554E8), [4] (/goto?url=CAESXwHEIkXXGcIzXZHUHSwkxXEqzijJCTNcl7GOAxEnZXIuVeps-rImFuG8SQlD9eez82pma3AIxqspLorc_0J30_kuFQfToRtMs5VO1odvmMJT5oYAVhIhPh3t444U3Y0B)
If you'd like me to dial in exact thread counts, batch sizes, or launch scripts, share:
• Your exact hardware (CPU, GPU/VRAM, or Apple Silicon chip)
• Whether you are optimizing for lowest time-to-first-token (prefill) or fastest tokens/sec generation (decode)
