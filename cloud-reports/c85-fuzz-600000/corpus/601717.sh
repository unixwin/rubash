x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    trap 'echo "DEBUG:$?:$x"' DEBUG
    set -o pipefail
    {
      for ((i=1;i<=3;i++)); do
        x+=a
        (( n+=1 ))
        printf '<%s>\n' "54:$x:$v" >&2
        (( n % 2 ))
        if [[ $x = b* ]]; then break; fi
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - DEBUG
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
exit "$?"
