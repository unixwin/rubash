x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a*)
        [[ -n $x ]] && {
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          x+=z
          printf '%s ' "15:$x"
          [[ $x = a* ]]
          trap - DEBUG
        } || echo "fallback:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
