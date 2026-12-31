x=ax
{
  (
    set -m
    (
      {
        for i in 1 2 3; do
          if [[ $x = b* ]]; then continue; fi
          printf '<%s>\n' "90:$x"
          echo "err:$x" >&2
          echo "iter:$?:$i"
        done
      } 3>&1 >out 2>&3
      echo "fd:$?"
      cat out
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
