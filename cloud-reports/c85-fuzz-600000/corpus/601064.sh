x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      case "$x$i" in
        a*)
          (
            (
              printf '<%s>\n' "48:$x:$v"
              (exit 0)
              exit 3
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } &>out
    echo "fd:$?"
    cat out
    return 0
  }
  inner b
  echo "fn:$?:$x"
}
outer ab "$x"
