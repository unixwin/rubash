x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a*)
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        (( $# == 0 )) && {
          {
            read -r v
            x+=z
            printf '%s\n' "88:$?:$x"
            (( n % 2 ))
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        } || echo "fallback:$?"
        trap - RETURN
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
