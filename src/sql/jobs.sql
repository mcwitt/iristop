WITH roots AS (
  SELECT DISTINCT coalesce(nullif(cluster,''),'__HUB_CLUSTER__') AS cluster, root_job_id
  FROM "iris.task_state"
  WHERE ts >= now() - INTERVAL '180 seconds' AND root_job_id <> ''
), recent AS (
  SELECT cluster, root_job_id, root_submitted_at_ms, job_id, submitted_at_ms,
         name, user_id, parent_job_id, backend_id, state, started_at, num_tasks,
         row_number() OVER (PARTITION BY cluster, job_id
                            ORDER BY submitted_at_ms DESC, ts DESC, seq DESC) AS rn
  FROM "iris.controller_db__jobs" INNER JOIN roots USING (cluster,root_job_id)
  WHERE ts >= now() - INTERVAL '37 days'
), active AS (
  SELECT * FROM recent
  WHERE rn = 1 AND state IN ('JOB_STATE_RUNNING','JOB_STATE_BUILDING','JOB_STATE_PENDING')
), attempts AS (
  SELECT cluster, root_job_id, root_submitted_at_ms, job_id, submitted_at_ms,
         task_id, attempt_id, state, node_name, worker_id, started_at,
         row_number() OVER (PARTITION BY cluster, job_id, submitted_at_ms, task_id
                            ORDER BY attempt_id DESC, ts DESC, seq DESC) AS rn
  FROM "iris.controller_db__task_attempts" INNER JOIN roots USING (cluster,root_job_id)
  WHERE ts >= now() - INTERVAL '37 days' AND job_id IN (SELECT job_id FROM active)
)
SELECT j.cluster, j.job_id, j.submitted_at_ms AS submitted, j.name, j.user_id,
       j.parent_job_id, j.backend_id, j.state, j.num_tasks,
       CAST(EXTRACT(EPOCH FROM j.started_at) * 1000 AS BIGINT) AS started,
       c.priority_band, c.accelerator_kind, c.accelerator_type, c.accelerators_per_task,
       c.res_cpu_millicores, c.res_memory_bytes, json_get(c.tags,'category') AS category,
       a.task_id, a.attempt_id, a.state AS task_state,
       coalesce(nullif(a.node_name,''),a.worker_id) AS node,
       CAST(EXTRACT(EPOCH FROM a.started_at) * 1000 AS BIGINT) AS attempt_start
FROM active j
LEFT JOIN "iris.controller_db__job_config" c
  ON c.cluster=j.cluster AND c.root_job_id=j.root_job_id AND c.root_submitted_at_ms=j.root_submitted_at_ms
 AND c.job_id=j.job_id AND c.submitted_at_ms=j.submitted_at_ms
 AND c.ts >= now() - INTERVAL '37 days'
LEFT JOIN attempts a
  ON a.cluster=j.cluster AND a.root_job_id=j.root_job_id AND a.root_submitted_at_ms=j.root_submitted_at_ms
 AND a.job_id=j.job_id AND a.submitted_at_ms=j.submitted_at_ms AND a.rn=1
LIMIT 50001
