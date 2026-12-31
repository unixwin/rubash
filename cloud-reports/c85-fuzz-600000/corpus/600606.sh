x=a
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local v=$x
    [[ $x = a* ]] && {
      case "$x" in
        a*|b*)
          printf '<%s>\n' "16:$x:$1:$#" >&2
          echo "err:$x" >&2
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    return 3
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
trap - ERR
