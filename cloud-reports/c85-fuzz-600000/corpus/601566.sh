x=b
(
  set -m
  (
    for ((i=1;i<=3;i++)); do
      {
        x+=z
        printf '<%s>\n' "88:$?:$x"
        (( n % 2 ))
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      if (( i > 1 )); then continue; fi
      echo "iter:$?:$i"
    done
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
