x=b
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      case "$x$i" in
        a*|b*)
          (( n+=1 ))
          printf '<%s>\n' "91:$x:$1:$#" >&2
          (exit 3)
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      return "$?"
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
