-- Run the production query in this transaction so now() stays fixed.
BEGIN;
CREATE TEMP TABLE "iris.task_state" AS
SELECT cluster, root_job_id, 1 AS pending, now() - age AS ts
FROM (VALUES ('amber', INTERVAL '30 seconds'), ('blue', INTERVAL '10 seconds')) c(cluster, age)
CROSS JOIN (VALUES (''), ('/ada/train')) r(root_job_id);

-- Amber dispatched its pending task after its heartbeat. Blue queued a
-- retry between the two heartbeats. Both must appear in their own snapshots.
CREATE TEMP TABLE "iris.controller_db__tasks" AS
SELECT cluster, '/ada/train' AS root_job_id, 1 AS root_submitted_at_ms,
       '/ada/train' AS job_id, 1 AS submitted_at_ms, 0 AS task_id,
       attempt AS current_attempt_id, state, now() - INTERVAL '60 seconds' AS task_submitted_at,
       now() - age AS ts, 1 AS seq
FROM (VALUES
  ('amber', -1, 'TASK_STATE_PENDING', INTERVAL '60 seconds'),
  ('amber',  0, 'TASK_STATE_RUNNING', INTERVAL '20 seconds'),
  ('blue',   0, 'TASK_STATE_RUNNING', INTERVAL '50 seconds'),
  ('blue',   0, 'TASK_STATE_PENDING', INTERVAL '10 seconds')
) t(cluster, attempt, state, age);

CREATE TEMP TABLE "iris.controller_db__task_attempts" AS
SELECT cluster, root_job_id, job_id, submitted_at_ms, task_id, current_attempt_id AS attempt_id,
       now() - INTERVAL '15 seconds' AS finished_at, ts
FROM "iris.controller_db__tasks" WHERE cluster='blue' AND state='TASK_STATE_PENDING';

CREATE TEMP TABLE "iris.controller_db__job_config" AS
SELECT DISTINCT cluster, root_job_id, root_submitted_at_ms, job_id, submitted_at_ms,
       'batch' AS priority_band, 'gpu' AS accelerator_kind, 4 AS accelerators_per_task,
       task_submitted_at AS ts
FROM "iris.controller_db__tasks";

CREATE TEMP TABLE "iris.controller_db__jobs" AS
SELECT *, 1 AS num_tasks, ts AS started_at FROM "iris.controller_db__tasks" WHERE false;
