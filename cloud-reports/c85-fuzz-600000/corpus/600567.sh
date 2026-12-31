x=by
case "$x$i" in
  a*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "36:$?:$x"
            false
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        return 0
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
