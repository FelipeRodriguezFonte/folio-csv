import { test, expect } from '@playwright/test'
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process'
import { createInterface } from 'node:readline'
import { mkdirSync, writeFileSync, appendFileSync, rmSync } from 'node:fs'

let child: ChildProcessWithoutNullStreams
const large = process.cwd() + '/.build/large-test.csv'
const orders = process.env.FOLIO_5GB
test.beforeEach(async ({ page }, testInfo) => {
  const big = testInfo.title.includes('archivo grande')
  const file = big ? large : testInfo.title.includes('5 GB') ? orders : undefined
  mkdirSync('.build', { recursive: true })
  if (big) {
    writeFileSync(large, 'ID;Ciudad;Importe;Texto\r\n')
    for (let b = 0; b < 100; b++) {
      let chunk = ''
      for (let i = 0; i < 10000; i++) {
        const id = b * 10000 + i
        chunk += id + ';' + (id % 2 ? 'Sevilla' : 'Vigo') + ';' + (id % 250) + ',50;"uno;dos\ntres"\r\n'
      }
      appendFileSync(large, chunk)
    }
  }
  child = spawn('src-tauri/target/release/examples/bridge', [], { stdio: 'pipe' })
  const queue: ((reply: object) => void)[] = []
  createInterface({ input: child.stdout }).on('line', (line) => queue.shift()?.(JSON.parse(line)))
  await page.exposeFunction(
    'engine',
    (request: object) =>
      new Promise((resolve) => {
        queue.push(resolve)
        if (file && (request as any).action === 'open') (request as any).path = file
        child.stdin.write(JSON.stringify(request) + '\n')
      }),
  )
  await page.addInitScript(() => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      value: {
        invoke: async (_: string, args: any) => {
          const result = await (window as any).engine(args.request)
          if (result.error) throw new Error(result.error)
          return result.data
        },
      },
    })
  })
  page.on('pageerror', (e) => console.error('UI', e))
  await page.goto('/')
  if (!file) await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
})
test.afterEach(() => {
  child.kill()
  rmSync(large, { force: true })
})
test('tabla, filtros combinados y vistas', async ({ page }) => {
  await page.screenshot({ path: '.build/main.png' })
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Valor', { exact: true }).fill('madrid')
  await dialog.getByText('Añadir condición').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Operador').nth(1).selectOption('gt')
  await dialog.getByLabel('Valor', { exact: true }).nth(1).fill('500')
  await dialog.getByText('Añadir grupo').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(2).selectOption({ label: 'Estado' })
  await dialog.getByLabel('Valor', { exact: true }).nth(2).fill('entregado')
  await page.screenshot({ path: '.build/filters.png' })
  await dialog.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.statusbar .query-time')).toHaveAccessibleName(/^Filtro .+ (ms|s)$/)
  await expect(page.locator('.tr').first()).toContainText('Madrid')
  await expect(page.locator('.tr').first()).toContainText('Entregado')
  await page.getByText('Guardar vista', { exact: true }).click()
  await page.getByPlaceholder('Mi vista').fill('Favoritos')
  await page.getByRole('button', { name: 'Guardar', exact: true }).click()
  await expect(page.getByText('Favoritos')).toBeVisible()
  await page.getByText('Todas las filas').click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await expect(page.locator('.query-time')).toHaveCount(0)
  await page.getByText('Favoritos').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.query-time')).toContainText('Filtro')
  await expect(page.locator('.query-time')).toHaveAttribute('data-mode', 'cache')
})
test('edición, deshacer, rehacer, búsqueda y navegación', async ({ page }) => {
  await page.getByText('PED-34850', { exact: true }).dblclick()
  const input = page.getByLabel('Editar celda')
  await input.fill('Mi pedido editado')
  await input.press('Enter')
  await expect(page.getByText('Mi pedido editado')).toBeVisible()
  await page.getByTitle(/Deshacer/).click()
  await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
  await page.getByTitle('Rehacer').click()
  await expect(page.getByText('Mi pedido editado')).toBeVisible()
  await page.getByLabel('Buscar en la tabla').fill('Mi pedido editado')
  await expect(page.locator('.resultcount')).toContainText('1 de 24.850')
  await page.getByTitle('Borrar búsqueda').click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('24850')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.getByText('PED-10001', { exact: true })).toBeVisible()
  await expect(page.getByRole('row').count()).resolves.toBeLessThan(35)
})
test('ordenación, ocultar columnas, ventana pequeña y tema', async ({ page }) => {
  await page.getByTitle('Más de 500 €', { exact: true }).click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.query-time')).toContainText('Filtro y orden')
  await expect(page.locator('.tr').first()).toContainText('6245,00')
  await page.getByTitle('Columnas', { exact: true }).click()
  await page.locator('.columns').getByText('Cliente', { exact: true }).click()
  await page.getByTitle('Columnas', { exact: true }).click()
  await expect(page.getByRole('columnheader', { name: 'Cliente' })).not.toBeVisible()
  await page.getByText('Preferencias', { exact: true }).click()
  await page.getByLabel('Apariencia').selectOption('dark')
  await page.getByText('Listo', { exact: true }).click()
  await page.setViewportSize({ width: 840, height: 600 })
  await expect(page.locator('.query-time b')).toBeInViewport()
  await page.screenshot({ path: '.build/small.png' })
  await page.getByTitle('Ocultar panel lateral').click()
  await expect(page.getByTitle('Mostrar panel lateral')).toBeVisible()
})
test('archivo grande, desplazamiento, salto y edición dentro del filtro', async ({ page }) => {
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('900001')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.getByText('900000', { exact: true })).toBeInViewport()
  await page.mouse.move(600, 440)
  await page.mouse.wheel(0, 120)
  await expect(page.locator('.statusbar')).toContainText('Fila 900.004')
  await page.getByLabel('Buscar en la tabla').fill('999999')
  await expect(page.locator('.resultcount')).toHaveText('1 de 1.000.000 filas')
  await page.getByRole('gridcell', { name: 'Sevilla' }).dblclick()
  await page.getByLabel('Editar celda').fill('Madrid')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.getByRole('gridcell', { name: 'Madrid' })).toBeVisible()
  await page.getByTitle('Borrar búsqueda').click()
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('1000000')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.locator('.tr').last()).toContainText('Madrid')
  await expect(page.getByText('999999', { exact: true })).toBeInViewport()
  expect(await page.getByRole('row').count()).toBeLessThan(35)
})
test('conserva las reglas al corregir rangos y permite elegir valores', async ({ page }) => {
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Operador').selectOption('between')
  await dialog.getByLabel('Valor', { exact: true }).fill('500')
  await dialog.getByLabel('Hasta').fill('5')
  await dialog.getByText('Aplicar filtros').click()
  await expect(dialog.getByRole('alert')).toContainText('límite')
  await expect(dialog.getByLabel('Valor', { exact: true })).toHaveValue('500')
  await dialog.getByLabel('Hasta').fill('1200')
  await dialog.getByText('Añadir condición').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Operador').nth(1).selectOption('in')
  await dialog.getByText('Elegir', { exact: true }).click()
  await dialog.getByRole('button', { name: 'Madrid', exact: true }).click()
  await dialog.getByRole('button', { name: 'Vigo', exact: true }).click()
  await dialog.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.tr').first()).toContainText(/Madrid|Vigo/)
})

test('el cronómetro conserva la última consulta si se cancela la siguiente', async ({ page }) => {
  const clock = page.locator('.statusbar .query-time')
  const search = page.getByLabel('Buscar en la tabla')
  await expect(clock).toHaveCount(0)
  await search.fill('texto-inexistente-3856')
  await expect(page.locator('.resultcount')).toHaveText('0 de 24.850 filas')
  const previous = await clock.innerText()
  await page.evaluate(() => {
    // Simulate cancellation because the test bridge handles requests serially.
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    let cancel: () => void
    host.invoke = (cmd: string, args: any) => {
      if (args.request.action === 'query') {
        return new Promise((_, reject) => {
          cancel = () => reject(new Error('Operación cancelada.'))
        })
      }
      if (args.request.action === 'cancel') {
        cancel()
        return Promise.resolve()
      }
      return invoke(cmd, args)
    }
  })
  await search.fill('Madrid')
  await expect(page.getByRole('timer')).toContainText('En curso')
  await expect(clock.locator('b')).toHaveText(/0,[2-9] s|[1-9]\d*,\d s/)
  await page.getByRole('button', { name: 'Cancelar', exact: true }).click()
  await expect(page.getByRole('timer')).toHaveCount(0)
  expect(await clock.innerText()).toBe(previous)
  await expect(search).toHaveValue('texto-inexistente-3856')
})

if (orders) {
  test('tiempo del filtro de referencia en los pedidos de 5 GB', async ({ page }) => {
    test.setTimeout(120000)
    const result = page.locator('.resultcount')
    const clock = page.locator('.statusbar .query-time')
    await expect(result).toHaveText('34.379.765 filas', { timeout: 60000 })
    await page.getByRole('button', { name: 'Filtros', exact: true }).click()
    const dialog = page.getByRole('dialog')
    const rules = [
      ['Ciudad', 'eq', 'Madrid'],
      ['Estado', 'eq', 'En tránsito'],
      ['Importe', 'gte', '500'],
    ]
    for (const [i, [column, op, value]] of rules.entries()) {
      if (i) await dialog.getByText('Añadir condición').click()
      await dialog.getByLabel('Columna', { exact: true }).nth(i).selectOption({ label: column })
      await dialog.getByLabel('Operador').nth(i).selectOption(op)
      await dialog.getByLabel('Valor', { exact: true }).nth(i).fill(value)
    }
    await dialog.getByText('Aplicar filtros').click()
    await expect(page.getByRole('timer')).toContainText('En curso')
    await expect(result).toHaveText('152.897 de 34.379.765 filas', { timeout: 60000 })
    await expect(clock).toHaveAccessibleName(/^Filtro (?:\d+,\d\d s|\d+ ms)$/)
    await expect(clock).toHaveAttribute('data-mode', 'parallel')
    await expect(clock).toHaveAttribute('title', /34\.379\.765 filas evaluadas/)
    await expect(page.locator('.tr').first()).toContainText('Madrid')
    await expect(page.locator('.tr').first()).toContainText('PED-00000077')
    console.log('Filtro sin caché', await clock.locator('b').innerText())
    await page.screenshot({ path: '.build/tiempo-pedidos.png' })
    await page.setViewportSize({ width: 800, height: 540 })
    await expect(clock.locator('b')).toBeInViewport()
    await expect(page.getByTitle('Cambiar opciones de lectura')).toBeInViewport({ ratio: 1 })
    await page.screenshot({ path: '.build/tiempo-pedidos-compacta.png' })
    await page.setViewportSize({ width: 1390, height: 870 })
    const reopen = async () => page.getByRole('button', { name: /^Filtros/ }).click()
    await reopen()
    await dialog.getByText('Aplicar filtros').click()
    await expect(clock).toHaveAttribute('data-mode', 'cache')
    await expect(result).toHaveText('152.897 de 34.379.765 filas')
    console.log('Repetición', await clock.locator('b').innerText())
    await reopen()
    await dialog.getByText('Añadir condición').click()
    await dialog.getByLabel('Columna', { exact: true }).nth(3).selectOption({ label: 'Canal' })
    await dialog.getByLabel('Operador').nth(3).selectOption('eq')
    await dialog.getByLabel('Valor', { exact: true }).nth(3).fill('Web')
    await dialog.getByText('Aplicar filtros').click()
    await expect(result).toHaveText('35.738 de 34.379.765 filas', { timeout: 60000 })
    await expect(clock).toHaveAttribute('data-mode', 'incremental')
    await expect(clock).toHaveAttribute('title', /152\.897 filas evaluadas/)
    console.log('Refinar con Canal Web', await clock.locator('b').innerText())
    await page.screenshot({ path: '.build/tiempo-incremental.png' })
  })
}
