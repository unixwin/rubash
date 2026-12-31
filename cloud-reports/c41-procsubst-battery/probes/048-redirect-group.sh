{ read first; read second; printf '%s-%s' "$second" "$first"; } < <(printf 'wax\nwick\n')
