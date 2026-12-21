-- Backs keyset pagination in get_readings_filtered_paginated, which filters by
-- device_id and pages on (arrived_timestamp, id) DESC.
CREATE INDEX idx_readings_device_arrived_id
    ON readings (device_id, arrived_timestamp DESC, id DESC);
