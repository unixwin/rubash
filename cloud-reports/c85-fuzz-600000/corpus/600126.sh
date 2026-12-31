x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      case "$x$1" in
        a*|b*)
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            (( n+=1 ))
            printf '%s\n' "28:$x:$v" >&2
            :
            if (( i == 2 )); then continue; fi
            :
          done
          trap - DEBUG
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } &>out
    echo "fd:$?"
    cat out
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
