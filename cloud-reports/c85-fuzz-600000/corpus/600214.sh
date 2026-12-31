x=by
for ((i=1;i<=2;i++)); do
  :
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        (
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          [[ -n $x ]] && {
            printf '<%s>\n' "9:$?:$x"
            false
          } || echo "fallback:$?"
          trap - RETURN
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      return 0
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  if (( i > 1 )); then continue; fi
done
