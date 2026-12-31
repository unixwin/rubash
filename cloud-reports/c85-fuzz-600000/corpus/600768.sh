x=ax
[[ -n $x ]] && {
  v=$(
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        printf '%s ' "95:$x" >&2
        :
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
    trap - ERR
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
exit "$?"
