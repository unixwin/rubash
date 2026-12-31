set -- a bb aba
x='abBA'
printf '[%s]' L"${w:=$(((${#@} * $(printf %s $((${u:-3} % 3)))) % 3))}"_ "${x%*a}"
