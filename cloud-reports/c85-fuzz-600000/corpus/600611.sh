x=ax
{
  set -o pipefail
  {
    (
      set -m
      (
        if [[ -n $x ]]; then
          x+=z
          printf '<%s>\n' "29:$x:$i:$j" >&2
          (exit 5)
        else
          echo "no:$x"
        fi
      ) &
      wait -f %+
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
