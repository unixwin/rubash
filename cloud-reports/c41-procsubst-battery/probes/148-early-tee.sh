seq 120000 | tee >(head -n1) >/dev/null
echo "tee=$?" >&2
