x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a|b?)
        {
          (
            set -m
            (
              x+=z
              printf '<%s>\n' "42:$x:$1:$#"
              false
              exit "$?"
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        } >out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
