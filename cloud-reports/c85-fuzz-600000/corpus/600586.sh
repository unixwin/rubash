x=ax
if ! false; then
  for i in 1 2 3; do
    for j in a b; do
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      set -o pipefail
      {
        (
          set -m
          (
            (( n+=1 ))
            printf '%s ' "99:$x:$1:$#"
            false
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - DEBUG
      if (( i > 1 )); then break 2; fi
      echo "iter:$?:$i"
    done
  done
else
  echo "no:$x"
fi
exit "$?"
