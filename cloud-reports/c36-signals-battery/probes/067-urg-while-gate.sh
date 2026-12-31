armed=1
trap 'armed=0' SIGURG
while ((armed)); do
  kill -URG $$
  if ((armed)); then echo stale; break; fi
done
echo gate-$armed
