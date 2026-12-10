# Workers

Scores are measured pass rates (percent) per task family.

| Worker | Kind | Where | Cost per step | Model size | code | maker | manager |
|---|---|---|---|---|---|---|---|
| w-2b | local model | local | $0.00 | 2B | 40 | 30 | 55 |
| w-4b | local model | local | $0.00 | 4B | 70 | 60 | 65 |
| w-9b | local model | local | $0.00 | 9B | 85 | 75 | 80 |
| flash | cloud model | cloud | $0.00 (free tier) | large | 88 | 82 | 85 |
| haiku | cloud model | cloud | $0.01 | large | 90 | 85 | 88 |

## Steps waiting for a worker

| Step | Plan | Family | Minimum score | Privacy |
|---|---|---|---|---|
| 3 | doorbell | code | 60 | local-only |
| 6 | doorbell | maker | 80 | any |

## Routing rules (apply in this order)

1. If the step's privacy is local-only, cloud workers are not allowed.
2. The worker's score for the step's family must be at least the step's minimum score.
3. Of the workers left, pick the lowest cost per step.
4. If costs tie, pick the smallest model.
