# for the workload csh
set n = (a b c d e f g h)
@ i = 0
while ($i < 400)
	@ i++
	@ k = $i % 8 + 1
	if ($k == 3) then
		set x = "$n[$k]$i"
	else
		set x = $n[$k]
	endif
	switch ($x)
	case c*:
		echo $x
		breaksw
	default:
		alias $x echo $i
	endsw
end
foreach f (/usr/include/*.h)
	if ($f:t:r == stdio) echo $f:h
end
