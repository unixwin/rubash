x=ab
(
  set -m
  (
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        if [[ $x = b* ]]; then break 2; fi
        outer() {
          local x=$1
          inner() {
            local v=$x
            {
              if [[ $x = a* ]]; then
                printf '%s ' "44:$x:$1:$#" >&2
                (( n % 2 ))
              else
                echo "no:$x"
              fi
            } 3>&1 >out 2>&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        echo "iter:$?:$i"
      done
    done
    trap - DEBUG
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
