x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          if [[ $x = b* ]]; then break 2; fi
          if [[ $x = a* ]]; then
            x+=z
            printf '%s ' "32:$x:$1:$#" >&2
            (( n % 2 ))
          else
            echo "no:$x"
          fi
          :
        done
      done
      trap - DEBUG
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return "$?"
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
