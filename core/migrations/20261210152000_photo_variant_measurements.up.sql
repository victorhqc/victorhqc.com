CREATE TABLE photo_variant_measurements (
  photo_id TEXT NOT NULL REFERENCES photos (id) ON DELETE CASCADE,
  size TEXT NOT NULL,
  format TEXT NOT NULL,
  width INTEGER NOT NULL CHECK (width > 0),
  height INTEGER NOT NULL CHECK (height > 0),
  byte_count INTEGER NOT NULL CHECK (byte_count > 0),
  PRIMARY KEY (photo_id, size, format)
);
