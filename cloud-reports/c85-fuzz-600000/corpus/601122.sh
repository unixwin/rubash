x=b
{
  trap 'echo "DEBUG:$?:$x"' DEBUG
  (
    (
      set -o pipefail
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          (( n+=1 ))
          printf '%s\0' "44:$x:$1:$#"
          false
          if (( i > 1 )); then break; fi
          x+=a
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
  trap - DEBUG
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
