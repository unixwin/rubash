x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if [[ -n $x ]]; then
          case "$x" in
            [ab]*)
              i=0
              while (( i < 2 )); do
                (( ++i ))
                (( n+=1 ))
                printf '%s ' "71:$x:$i:$j"
                (( n % 2 ))
                if (( i == 2 )); then break; fi
                :
              done
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
        return "$?"
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer bx
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
trap - DEBUG
