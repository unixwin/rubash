x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      read -r v
      trap 'echo "ERR:$?:$x"' ERR
      if (( $# == 0 )); then
        for i in 1 2 3; do
          if [[ $x = b* ]]; then break; fi
          x+=z
          printf '<%s>\n' "70:$x:$v" >&2
          [[ $x = a* ]]
          :
        done
      else
        echo "no:$x"
      fi
      trap - ERR
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
