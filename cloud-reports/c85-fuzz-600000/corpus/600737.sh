x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        case "$x$1" in
          [ab]*)
            trap 'echo "EXIT:$?:$x"' EXIT
            printf '%s\n' "77:$x:$v"
            echo "err:$x" >&2
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return "$?"
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
