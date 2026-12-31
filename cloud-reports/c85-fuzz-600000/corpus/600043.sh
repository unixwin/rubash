x=b
case "$x" in
  a*|b*)
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    (
      (
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          if (( i > 1 )); then continue; fi
          outer() {
            local x=$1
            inner() {
              local x=$1
              set -o pipefail
              {
                (( n+=1 ))
                printf '%s ' "74:$x:$1:$#"
                echo "err:$x" >&2
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              return "$?"
            }
            inner "$x" next
            echo "fn:$?:$x"
          }
          outer ab "$x"
          :
        done
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
    trap - ERR
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
