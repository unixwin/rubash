x=ax
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      [[ $x = a* ]] && {
        (
          (
            printf '%s\n' "51:$x:$v"
            (( n % 2 ))
            exit "$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } || echo "fallback:$?"
      return "$?"
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
)
echo "sub:$?:$v"
exit "$?"
