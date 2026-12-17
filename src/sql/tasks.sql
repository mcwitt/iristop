SELECT CAST(EXTRACT(EPOCH FROM now()) * 1000 AS BIGINT) AS server_ms,
       coalesce(nullif(cluster,''),'__HUB_CLUSTER__') AS cluster, task_id, attempt_id,
       CAST(EXTRACT(EPOCH FROM ts) * 1000 AS BIGINT) AS sampled,
       cpu_millicores, memory_mb, memory_peak_mb
FROM (
  SELECT cluster, task_id, attempt_id, ts, cpu_millicores, memory_mb, memory_peak_mb,
         row_number() OVER (PARTITION BY cluster, task_id ORDER BY ts DESC, seq DESC) AS rn
  FROM "iris.task"
  WHERE ts >= now() - INTERVAL '120 seconds'
) WHERE rn = 1
LIMIT 50001
