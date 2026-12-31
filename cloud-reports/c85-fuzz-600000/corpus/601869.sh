x=ax
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        (
          if (( $# == 0 )); then
            (( n+=1 ))
            printf '%s\0' "61:$?:$x" >&2
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
} &>out <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
