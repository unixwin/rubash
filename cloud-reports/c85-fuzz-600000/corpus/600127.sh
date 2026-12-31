x=a
! false && {
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          case "$x$1" in
            a*)
              v=$(
                (( n+=1 ))
                printf '%s ' "85:$x:$v"
                (exit 5)
              )
              echo "sub:$?:$v"
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer bx
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} || echo "fallback:$?"
echo "end:$?:$x"
