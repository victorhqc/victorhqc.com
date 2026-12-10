CREATE TABLE collections (
  slug TEXT PRIMARY KEY NOT NULL,
  title TEXT NOT NULL,
  navigation_position INTEGER NOT NULL UNIQUE,
  source_tag TEXT NOT NULL,
  is_landing BOOLEAN NOT NULL DEFAULT FALSE CHECK (is_landing IN (FALSE, TRUE))
);

CREATE UNIQUE INDEX collections_one_landing ON collections (is_landing) WHERE is_landing = TRUE;

INSERT INTO collections (slug, title, navigation_position, source_tag, is_landing) VALUES
  ('portfolio', 'Portfolio', 0, 'portfolio', TRUE),
  ('street', 'Street', 1, 'street', FALSE),
  ('postcards', 'Postcards', 2, 'postcards', FALSE),
  ('film', 'Film', 3, 'film', FALSE),
  ('mexico', 'Mexico', 4, 'mexico', FALSE),
  ('berlin', 'Berlin', 5, 'berlin', FALSE),
  ('japan', 'Japan', 6, 'japan', FALSE),
  ('bikes', 'Bikes', 7, 'bikes', FALSE),
  ('close-ups', 'Close-Ups', 8, 'close-ups', FALSE);
