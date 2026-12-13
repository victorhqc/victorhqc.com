ALTER TABLE photo_variant_measurements
  ADD COLUMN sha256 BLOB CHECK (length(sha256) = 32);
