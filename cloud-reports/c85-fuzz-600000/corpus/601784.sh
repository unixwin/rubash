x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      case "$x$1" in
        a|b?)
          (( n+=1 ))
          printf '%s\0' "31:$x"
          false
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - ERR
      if (( i > 1 )); then break; fi
      echo "iter:$?:$i"
    done
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
