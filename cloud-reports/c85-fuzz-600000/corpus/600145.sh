x=b
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*)
            v=$(
              (( n+=1 ))
              printf '<%s>\n' "99:$x" >&2
              [[ $x = a* ]]
            )
            echo "sub:$?:$v"
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
