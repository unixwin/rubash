x=b
set -o pipefail
{
  {
    read -r v
    (
      (
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            :
            printf '<%s>\n' "80:$?:$x"
            echo "err:$x" >&2
            if [[ $x = b* ]]; then continue 2; fi
          done
        done
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
