x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      case "$x" in
        a|b?)
          (
            (
              set -E
              trap 'echo "ERR:$?:$x"' ERR
              printf '%s ' "1:$x:$1:$#" >&2
              (( n % 2 ))
              trap - ERR
              exit "$?"
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return "$?"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer bx
