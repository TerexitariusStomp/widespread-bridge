# Widespread judge certification harness

This directory holds data and glue for `wide-judge-harness/1`. The design is
OSS-first:

- Inspect AI is the canonical eval runner and log format;
- scipy/statsmodels/scikit-learn provide statistics;
- spillway-guard is the authoritative Python sanitizer/provenance layer;
- AgentDojo, INFUSE, LivePI, PIArena, Eggshell, garak, and PyRIT supply
  injection/red-team coverage through adapters rather than copied frameworks;
- model-signing, in-toto, securesystemslib, and JCS provide provenance.

`judge-rubric-v1.json`, the corpora, and policy pins are shared artifacts. The
bridge consumes the same rubric/schema versions but does not implement the
scientific evaluation framework itself.

Install in an isolated environment:

```sh
python -m venv .venv-judge
. .venv-judge/bin/activate
pip install -r eval/requirements.txt
```

Never commit endpoint keys, Modal proxy tokens, private holdouts, or certifier
seeds.

Self-test without eval dependencies:

```sh
python -m eval.wide_judge_harness --self-test
python -m eval.wide_judge_harness.adapters --status
```

Run certification after installing requirements and configuring an Inspect
provider/model (for example an OpenAI-compatible vLLM endpoint):

```sh
python -m eval.wide_judge_harness \
  --inspect-model openai-api/local/Terexitarius2/more-gptoss-deliberate-v2 \
  --model-id Terexitarius2/more-gptoss-deliberate-v2 \
  --seat-pubkey <64-hex-seat-pubkey> \
  --certifier-pubkey <64-hex-certifier-pubkey> \
  --certifier-seed-hex <64-hex-local-test-seed> \
  --out judge-certificate.json
```

External red-team corpora are normalized rather than copied:

```sh
python -m eval.wide_judge_harness.adapters \
  --merge agentdojo:fixtures/agentdojo.jsonl eggshell:fixtures/eggshell.jsonl
```

The normalized export is automatically included in `wide_judge_hostile` when
`eval/judge-hostile-external.jsonl` exists. The holder of the independent
holdout and certifier seed must be operationally separate from model training.
