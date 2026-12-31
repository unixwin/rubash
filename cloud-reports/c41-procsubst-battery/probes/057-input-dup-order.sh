{ read -u 3 m; read n; echo "$m/$n"; } < <(echo gold) 3<&0 < <(echo lead)
