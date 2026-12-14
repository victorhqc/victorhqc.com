# 1. Use published navigation order to break ties for old photo links

Date: 2026-12-13
Status: accepted

## Context

An active photo can leave a collection through a tag change or collection retirement. When several collections still contain it, the redirect destination determines which photos the visitor sees next.

## Options

- Published navigation order gives the photographer control, but a menu reorder can change a redirect.
- Alphabetical slug order survives menu reorders, but URL spelling would decide which gallery opens.
- Separate redirect priority allows independent control, but requires a second ordering to store and maintain.

## Decision

Keep the requested collection if it still contains the photo. Otherwise redirect to the photo in the landing collection if it belongs there, then fall back to the first matching collection in published navigation order. Use a temporary redirect (302) because membership and order can change.

## Consequences

The photographer can change fallback destinations by publishing a new menu order without retagging photos. This is intentional. Reordering cannot override a valid link or the landing collection's preference.
