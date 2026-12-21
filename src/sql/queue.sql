WITH ticks AS (
  SELECT coalesce(nullif(cluster,''),'__HUB_CLUSTER__') AS cluster, root_job_id, pending,
         ts, max(ts) OVER (PARTITION BY cluster) AS latest
  FROM "iris.task_state"
  WHERE ts >= now() - INTERVAL '180 seconds'
), roots AS (
  SELECT DISTINCT cluster, root_job_id, ts AS heartbeat_ts FROM ticks
  WHERE ts=latest AND pending>0 AND root_job_id<>''
), states AS (
  SELECT cluster, root_job_id, root_submitted_at_ms, job_id, submitted_at_ms,
         task_id, current_attempt_id, state, task_submitted_at, heartbeat_ts,
         row_number() OVER (PARTITION BY cluster,job_id,submitted_at_ms,task_id
                            ORDER BY ts DESC,seq DESC) AS rn
  FROM "iris.controller_db__tasks" INNER JOIN roots USING (cluster,root_job_id)
  -- Rank only changes visible at this cluster's heartbeat. A later dispatch
  -- must not erase a task counted as pending by that heartbeat.
  WHERE ts >= now() - INTERVAL '37 days' AND ts <= heartbeat_ts
), finishes AS (
  SELECT cluster, job_id, submitted_at_ms, task_id, attempt_id, max(finished_at) AS finished
  FROM "iris.controller_db__task_attempts" INNER JOIN roots USING (cluster,root_job_id)
  WHERE ts >= now() - INTERVAL '37 days' AND ts <= heartbeat_ts AND finished_at IS NOT NULL
  GROUP BY cluster, job_id, submitted_at_ms, task_id, attempt_id
), jobs AS (
  SELECT t.cluster, t.root_job_id, t.root_submitted_at_ms, t.job_id, t.submitted_at_ms,
         'pending' AS kind, CAST(count(*) AS BIGINT) AS tasks,
         CASE WHEN count(*)=count(CASE WHEN t.current_attempt_id<0 THEN t.task_submitted_at ELSE a.finished END)
              THEN CAST(EXTRACT(EPOCH FROM t.heartbeat_ts)*1000 AS BIGINT) -
                   CAST(EXTRACT(EPOCH FROM min(CASE WHEN t.current_attempt_id<0 THEN t.task_submitted_at ELSE a.finished END))*1000 AS BIGINT)
         END AS wait_ms
  FROM states t LEFT JOIN finishes a
    ON t.cluster=a.cluster AND t.job_id=a.job_id AND t.submitted_at_ms=a.submitted_at_ms
   AND t.task_id=a.task_id AND t.current_attempt_id=a.attempt_id
  WHERE t.rn=1 AND t.state='TASK_STATE_PENDING'
  GROUP BY t.cluster,t.root_job_id,t.root_submitted_at_ms,t.job_id,t.submitted_at_ms,t.heartbeat_ts
  UNION ALL
  SELECT cluster, root_job_id, root_submitted_at_ms, job_id, submitted_at_ms, 'recent',
         max(num_tasks), CAST(EXTRACT(EPOCH FROM min(started_at))*1000 AS BIGINT) - submitted_at_ms
  FROM "iris.controller_db__jobs"
  WHERE ts >= now() - INTERVAL '1 hour' AND started_at >= now() - INTERVAL '1 hour'
  GROUP BY cluster,root_job_id,root_submitted_at_ms,job_id,submitted_at_ms
)
SELECT j.cluster, j.kind, c.priority_band AS band, j.tasks,
       CASE WHEN c.accelerator_kind='gpu' THEN c.accelerators_per_task*j.tasks
            WHEN c.accelerators_per_task IS NOT NULL THEN 0 END AS gpus,
       j.wait_ms, j.job_id
FROM jobs j LEFT JOIN "iris.controller_db__job_config" c
  ON c.cluster=j.cluster AND c.root_job_id=j.root_job_id AND c.root_submitted_at_ms=j.root_submitted_at_ms
 AND c.job_id=j.job_id AND c.submitted_at_ms=j.submitted_at_ms AND c.ts >= now() - INTERVAL '37 days'
UNION ALL
SELECT cluster, 'heartbeat', NULL, pending, NULL, NULL, NULL
FROM ticks WHERE ts=latest AND root_job_id=''
LIMIT 50001
