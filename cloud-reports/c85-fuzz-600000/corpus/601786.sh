x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      case "$x" in
        a*)
          set -E
          trap 'echo "ERR:$?:$x" >&2' ERR
          x+=z
          printf '%s\n' "14:$x" >&2
          (exit 6)
          trap - ERR
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      if [[ $x = b* ]]; then break; fi
      :
    done
    return 0
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
