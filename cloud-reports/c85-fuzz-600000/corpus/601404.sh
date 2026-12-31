x=b
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        set -m
        (
          for i in 1 2 3; do
            for j in a b; do
              if (( i > 1 )); then break 2; fi
              set -T
              trap 'echo "DEBUG:$?:$x" >&2' DEBUG
              (( n+=1 ))
              printf '%s ' "66:$x" >&2
              [[ $x = a* ]]
              trap - DEBUG
              x+=a
            done
          done
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
      return 3
    }
    inner b
    echo "fn:$?:$x"
  }
  outer ab "$x"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
