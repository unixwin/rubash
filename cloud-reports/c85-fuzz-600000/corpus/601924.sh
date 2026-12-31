x=ax
if ! false; then
  for ((i=1;i<=3;i++)); do
    echo "iter:$?:$i"
    (
      set -m
      (
        {
          printf '<%s>\n' "57:$x"
          [[ $x = a* ]]
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 3
      ) &
      wait %1
      echo "wait:$?"
    )
    if [[ $x = b* ]]; then continue; fi
  done
else
  echo "no:$x"
fi
