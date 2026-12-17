WITH samples AS (
  SELECT coalesce(nullif(cluster,''),'__HUB_CLUSTER__') AS cluster, json_get(attributes_json,'node_name') AS node,
         json_get(attributes_json,'gpu_uuid') AS device,
         json_get(attributes_json,'gpu_index') AS gpu_index, name, value, timestamp_ms
  FROM "telemetry_v1.node_agent"
  WHERE service = 'iris-node-agent'
    AND timestamp_ms >= CAST(EXTRACT(EPOCH FROM now() - INTERVAL '120 seconds') * 1000 AS BIGINT)
    AND name IN ('gpu_sm_active_ratio','gpu_utilization_percent','gpu_memory_used_bytes','gpu_memory_total_bytes','hardware_inventory','gpu_memory_copy_utilization_percent')
), ranked AS (
  SELECT *, row_number() OVER (PARTITION BY cluster,node,device,name ORDER BY timestamp_ms DESC) AS rn
  FROM samples WHERE device IS NOT NULL AND node IS NOT NULL
)
SELECT cluster, CAST(EXTRACT(EPOCH FROM now()) * 1000 AS BIGINT) AS server_ms,
       node, device, max(gpu_index) AS gpu_index, min(timestamp_ms) AS sampled,
       100.0 * max(value) FILTER (WHERE name='gpu_sm_active_ratio') AS sm,
       max(value) FILTER (WHERE name='gpu_utilization_percent') AS busy,
       max(value) FILTER (WHERE name='gpu_memory_copy_utilization_percent') AS copy,
       max(value) FILTER (WHERE name='gpu_memory_used_bytes') AS used,
       max(value) FILTER (WHERE name='gpu_memory_total_bytes') AS capacity
FROM ranked WHERE rn=1 GROUP BY cluster,node,device
LIMIT 50001
