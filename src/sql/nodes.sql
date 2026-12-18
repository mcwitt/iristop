WITH samples AS (
  SELECT coalesce(nullif(cluster,''),'__HUB_CLUSTER__') AS cluster,
         json_get(attributes_json,'node_name') AS node,
         json_get(attributes_json,'gpu_uuid') AS device,
         json_get(attributes_json,'gpu_index') AS gpu_index,
         json_get(attributes_json,'source_replica_uid') AS replica,
         name, value, timestamp_ms, seq
  FROM "telemetry_v1.node_agent"
  WHERE service = 'iris-node-agent'
    AND timestamp_ms >= CAST(EXTRACT(EPOCH FROM now() - INTERVAL '120 seconds') * 1000 AS BIGINT)
    AND name IN ('gpu_sm_active_ratio','gpu_utilization_percent','gpu_memory_used_bytes',
                 'gpu_memory_total_bytes','hardware_inventory','gpu_memory_copy_utilization_percent',
                 'gpu_nvlink_receive_bytes_per_second','gpu_nvlink_transmit_bytes_per_second',
                 'node_memory_used_bytes','node_memory_total_bytes','node_disk_used_bytes',
                 'node_disk_total_bytes','node_network_receive_bytes','node_network_transmit_bytes')
), ranked AS (
  SELECT *, row_number() OVER w AS rn, lead(value) OVER w AS prior_value,
         lead(timestamp_ms) OVER w AS prior_ms, lead(replica) OVER w AS prior_replica
  FROM samples
  WHERE node IS NOT NULL AND (device IS NOT NULL OR name LIKE 'node%')
  WINDOW w AS (PARTITION BY cluster,node,device,name ORDER BY timestamp_ms DESC,seq DESC)
), latest AS (
  SELECT *, CASE WHEN replica=prior_replica AND timestamp_ms>prior_ms AND value>=prior_value
                 THEN (value-prior_value)*1000.0/(timestamp_ms-prior_ms) END AS rate
  FROM ranked WHERE rn=1
)
SELECT cluster, CAST(EXTRACT(EPOCH FROM now()) * 1000 AS BIGINT) AS server_ms,
       CASE WHEN device IS NULL THEN 'host' ELSE 'gpu' END AS kind,
       node, device, max(gpu_index) AS gpu_index, min(timestamp_ms) AS sampled,
       100.0 * max(value) FILTER (WHERE name='gpu_sm_active_ratio') AS sm,
       max(value) FILTER (WHERE name='gpu_utilization_percent') AS busy,
       max(value) FILTER (WHERE name='gpu_memory_used_bytes') AS used,
       max(value) FILTER (WHERE name='gpu_memory_total_bytes') AS capacity,
       max(value) FILTER (WHERE name='gpu_memory_copy_utilization_percent') AS copy,
       max(value) FILTER (WHERE name='gpu_nvlink_receive_bytes_per_second') AS link_rx,
       max(value) FILTER (WHERE name='gpu_nvlink_transmit_bytes_per_second') AS link_tx,
       max(value) FILTER (WHERE name='node_memory_used_bytes') AS ram_used,
       max(value) FILTER (WHERE name='node_memory_total_bytes') AS ram_total,
       max(value) FILTER (WHERE name='node_disk_used_bytes') AS disk_used,
       max(value) FILTER (WHERE name='node_disk_total_bytes') AS disk_total,
       max(rate) FILTER (WHERE name='node_network_receive_bytes') AS rx,
       max(rate) FILTER (WHERE name='node_network_transmit_bytes') AS tx
FROM latest GROUP BY cluster,node,device
LIMIT 50001
